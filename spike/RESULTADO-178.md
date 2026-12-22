# SAI-178 — Encode a bounded headless Bevy shot from a single live session

**Verdict: PASS on real hardware for AC1–AC4 as measured below**
(RTX 4060 Ti, Vulkan, DiscreteGpu). The portable binding logic
is proven without any device; the GPU claims rest only on the
live `encode` run rows in `spike/evidence/sai178-encode.jsonl`.
No software-only test is presented as GPU evidence anywhere.

One live session renders the rotating gallery: 256 radial
instances (SAI-167) of one resident prototype under a rotating
parent, a sweeping emissive marker, 24 frames at 24 fps,
576x324 limited-range YUV 4:2:0 through the discovered
external ffmpeg `libx264`. The encoder is deliberately slowed
(150 ms/frame by default, `SAI178_SLOW_ENCODER_MS` overrides)
so the 3-slot readback bound fills and backpressure — never a
fourth resident frame — absorbs the producer. The whole movie
is the artifact of one ordinary `saiakera::jobs` execution
(`bevy-encode-v1-d00e553db32a486b`); a first attempt is
cancelled mid-session from a second thread and the original
intention is retried to completion in the same session.

## Files

| File | Change |
|---|---|
| `src/headless_encode.rs` (new) | Portable binding: `EncodeProfile` + digest + backend name, `encode_intention`, hardware assessment, ffmpeg discovery, `FfmpegEncoder`, `decode_all_frames`, padded-row stripping, `ReadbackSlots`, `Reassembler<T>`, `EncodeCounters`/`EncodeReport`, 7 unit tests |
| `src/lib.rs` | `pub mod headless_encode` + module doc bullet |
| `tests/sai178_headless_encode.rs` (new) | Profile conflict before render; cancel-with-pending-work + retry of the original intention over the real ledger; encoder roundtrip when ffmpeg is present |
| `spike/src/encode.rs` (new) | Bevy session: one App/device, shared mesh/material handles, per-frame changed-transform updates, bounded readbacks, slow-encoder backpressure, decode + marker + pick verification, job flows (conflict, cancel, retry) |
| `spike/src/main.rs` | `encode` mode dispatch with the existing explicit-device guards (`SAI178_FORCE_NO_DEVICE=1` → limitation row, exit 2) |
| `spike/evidence/sai178-encode.jsonl` (new) | Final-binary evidence rows (deterministic movie digest reproduced across runs) |
| `scripts/gates.sh` | `headless_encode::` joins `G0_PURE_FILTERS` with a SAI-178 comment (SAI-171 precedent) |
| `spike/Cargo.lock` | Offline build sync only: adds `earcutr` (already a core dependency at the base; the spike lock had drifted). **No new Rust dependency was added by SAI-178** — the encoder is the external `ffmpeg` executable, discovered at runtime, never linked or bundled |

No second queue and no portable-renderer replacement: the
session reuses the SAI-072 seams (SubApps pumping, synchronous
pipelines, `Msaa::Off`, `Tonemapping::None`, bounded
texture-to-buffer readback, `ProbeMaterial`) and the SAI-159
ledger (identity, claiming, fencing, publication, retry).

## Commands run (worktree-local target only)

| Command | Result | Duration |
|---|---|---|
| `cargo test --offline --lib headless_encode::` | PASS 7/7 | compile 1m30s cold |
| `cargo test --offline --test sai178_headless_encode` | PASS 3/3 | 47s compile, 3.18s exec |
| `cargo build --release --offline --manifest-path spike/Cargo.toml` | PASS (first with `--locked` refused: stale spike lock at base; offline rebuild synced `earcutr`) | 4m06s cold |
| `cargo test --offline --manifest-path spike/Cargo.toml encode::` | PASS 2/2 (projection reference math) | — |
| `./target/release/sai024-bevy-spike encode` | **PASS exit 0**, summary `pass` | ~7.7–10.0s wall |
| `SAI178_FORCE_NO_DEVICE=1 … encode` | PASS (negative control): `device_absent` row, exit 2, no device created | instant |
| `VK_ICD_FILENAMES=…/lvp_icd.x86_64.json … encode` | PASS (negative control): `software_fallback_rejected`, 0 frames rendered, job `failed`, exit 2 | ~2s |
| `./target/release/sai024-bevy-spike procedural` (regression) | PASS exit 0, CPU/GPU parity Δ0 px at F72@500 | ~0.8s execute |
| `./scripts/gates.sh g1 headless_encode changed_profile cancel_with_pending encoder_chain` | PASS: executed=10 (7 unit + 3 integration), `sai178_headless_encode passed=3` | 14.15s warm (292s cold list/compile on first g1 attempt with a wrong filter name, caught by the selection guard) |
| `./scripts/gates.sh g0` | **FAIL — pre-existing at base**, see Limits | 157s |

## Evidence rows (final binary, `spike/evidence/sai178-encode.jsonl`)

- `discovery`: backend `bevy-encode-v1-d00e553db32a486b`, profile
  digest `d00e553d…f4912f`, 576x324, 24 fps, 24 frames, limited,
  yuv420p, encoder `libx264` (ffmpeg 9.0.2 discovered).
- `adapter`: `NVIDIA GeForce RTX 4060 Ti`, driver NVIDIA,
  `device_type: DiscreteGpu`, hardware assessed before rendering.
- `completed_job`: `…-g2`, generation 1, `rendered:true`,
  19,978 bytes, Blake3 `7a1389fe…b4437e` — identical digest and
  size reproduced on three separate runs.
- `decode`: 24 frames decoded in order, 24 distinct hashes,
  encoded order exact.
- `marker` frames 0/12/23: centroid error vs projected
  reference **0.90 / 0.80 / 0.60 px** (tolerance declared in
  code: 8 px), ~1060 marker pixels per frame.
- `pick`: `bay-203` → 1203 and `bay-194` → 1194 sampled from the
  real ID mask at their projected centres under the rotated
  parent; distinct, exact.
- `counters`: instances 256; mesh allocations/uploads 2/2 (one
  shared gallery prototype + marker); RGB material
  allocations/uploads 2/2 (one shared by all 256 equal
  bindings + marker); ID material allocations 256 (one per
  picked identity); RGB draws submitted 6,939 (27 rendered
  frames × 257 entities); ID draws 256; transform updates 50
  (parent yaw + marker per frame after the first, across both
  attempts); frames rendered 27 = attempts [3, 24]; readback
  admitted/released 27/27; **slots peak 3 frames / 2,239,488
  bytes; encoder backlog peak 3**; session initializations 1.

## Acceptance criteria

**AC1 — typed job discovers adapter, device, encoder; 24
distinct outputs in one session; decode-all + markers;
software fallback refused. PASS (live).** The `discovery`
row binds profile/encoder before any device exists; the
`adapter` row names the DiscreteGpu device assessed live;
`session_initializations: 1` across the cancelled attempt
and the retry. All 24 decoded frames are pairwise distinct
and in encoded order; marker centroids at frames 0/12/23
match the projected reference within 0.9 px. Software
rejection is proven three ways: unit-level
(`assess_hardware_device` refuses Cpu/llvmpipe, admits
DiscreteGpu), forced-absence (`SAI178_FORCE_NO_DEVICE=1` →
exit 2 before device creation), and live with only the
llvmpipe ICD exposed (`software_fallback_rejected`, 0 frames
rendered, job terminal `failed`, no movie).

**AC2 — shared mesh, shared equal materials, changed
transforms updated; separate allocation/upload/draw counters;
two distinct picked IDs under a rotated parent. PASS (live).**
One gallery mesh handle and one RGB material handle serve all
256 instances (counters: mesh 2/2 including the marker, RGB
materials 2/2 including the marker, ID materials 256 — one
per identity because picking requires it, reported on its own
axis). Only the parent yaw and marker transform move per
frame (`transform_updates`); instance locals are uploaded
once. Picks `bay-203`/`bay-194` sample their exact IDs
(1203/1194) from the real mesh ID pass at the final parent
rotation, at projected centres derived from the SAI-167
gallery affines composed with the parent affine.

**AC3 — bounded async readback by slots and bytes; padded
rows at width 577; even dimensions for 4:2:0; out-of-order
completions without duplicates/gaps; peak buffers and
backlog reported. PASS (logic + live bound).**
`ReadbackSlots` refuses a fourth resident frame
(`readback_slots_full`) and enforces the byte bound
independently (`readback_bytes_exceeded`); the unit test
holds 3 permits and proves refusal, peak stop at the bound,
and release. The live run with the slowed encoder reaches
peak 3 resident / 2,239,488 bytes and backlog peak 3, and
ends at 0 resident with admitted == released == 27.
`strip_padded_rows` is unit-proven at width 577 (tight 2308 →
padded 2560, sentinel padding never leaks into tight rows,
short buffers refused) and is the live readback path.
Odd dimensions are refused for `yuv420p` and admitted for
`rgba8` (unit). `Reassembler` is unit-proven for out-of-order
delivery, `duplicate_frame`, and `frame_gap` naming the first
missing sequence; the live session feeds every completion
through it and `encoded_order_ok` is exact. **NOT_RUN as a
live GPU phenomenon:** completions on the single render
queue arrive in order, so genuine out-of-order GPU
completion timing was not exercised — the guarantee proven
live is ordered delivery; the out-of-order logic is proven
at unit level only.

**AC4 — range/profile/encoder in the existing job identity;
changed profile conflicts before rendering; cancel with
pending readback + retry; single producer; no late
publication; no partial movie as complete; device-less
discovery, CPU build and Puerto tie preserved. PASS.**
The profile digest rides in the backend name, which
`job_id_for` hashes: unit tests rotate the digest per field
(range, encoder, CRF, dimensions) and derive different job
ids; the integration test and the live run both show
`idempotency_conflict` for a changed range under the same
key, with zero renders performed. Cancellation: a second
thread cancels the job record and the shared token after 3
frames rendered (readbacks in flight); the backend returns
no bytes, the job ends `cancelled` with no handle and no
artifact file, slots end at 0, and resubmission of the
original intention creates generation `g2` in the same
single session, completing with a verified receipt. The
partial encoder output is killed and its temp file removed
(`FfmpegEncoder::abort`/`Drop`); nothing partial can reach
the ledger because publication happens only inside
`jobs::execute` after a successful render, fenced by
generation. Device-less discovery still works
(`capabilities` mode, exit 0, no device), the default CPU
build compiles and tests without the spike (no new
dependency anywhere), and the Puerto tie rule is untouched
(`procedural` regression: F72 parity Δ0 px).

## Definition of done

- **DoD1 — typed consumer + negative controls, separated
  verdicts. PASS.** Public entry points:
  `saiakera::headless_encode` (core) and the spike `encode`
  mode. Negative controls: forced-no-device, live
  llvmpipe-only ICD, missing-encoder path (unit/integration),
  changed-profile conflict, duplicate/gap reassembly,
  padded-buffer refusal. PASS/FAIL/NOT_RUN are kept separate
  per claim above; GPU PASS rests solely on the DiscreteGpu
  evidence rows. On a host without a hardware device the
  same binary reports `device_absent`/NOT_RUN-grade rows —
  never PASS by software.
- **DoD2 — shared descriptor, bounded typed result, MCP
  absence explicit. PASS.** `EncodeProfile`/`EncodeReport`
  (`saiakera.headless-encode-report.v1`, counters on separate
  axes, no paths, no payloads) and `EncodeError` are the
  typed success/failure shapes. There is deliberately **no
  MCP tool**: encoding is a long-running write executed by
  the local job ledger, and the MCP surface is read-only.
  Local typed use is the whole interface; a future transport
  would serialize these schemas unchanged.
- **DoD3 — English examples/contracts + regression through
  the existing selector. PASS.** New code, tests and this
  report are in English. Regression runs through the
  existing gates selector: `headless_encode::` added to
  `G0_PURE_FILTERS`; `./scripts/gates.sh g1 headless_encode
  changed_profile cancel_with_pending encoder_chain` →
  PASS (10 executed); spike `procedural` regression PASS.
- **DoD4 — written self-review of the resource/publication/
  trust boundary. Below; supervisor contrast requested.**

## Auto-review — resource, publication and trust boundaries

**Resources.** Residency is accounted by RAII permits, not
by trusting the loop: a frame is resident exactly while its
`SlotPermit` lives inside the queue or the reassembler, and
admission beyond 3 slots or the byte bound is refused in the
core pool — the producer cannot exceed the bound even if the
encoder stalls forever; it stalls on backpressure instead.
The single mapped readback buffer is reused only after each
pass is polled to completion, so buffer reuse never aliases
two frames. The encoder child owns a temp movie file;
`finish` reads it and removes it, `abort`/`Drop` kills and
removes it, so neither a cancelled session nor a panic path
leaks a process or a partial file. Cancellation drops the
queue and reassembler before the residency snapshot, which
is why the cancelled row honestly reports 0 resident.
Residual risk I accept and declare: draws are counted at
the submission seam (visible entities per pass), not from
hardware counters, and shadow-map draws are absent by
construction here (shadows off in this session) — the
counter name says `draws_*_submitted` for exactly that
reason. GPU memory freed on drop is asserted only through
slot/queue counts and the single-session lifecycle, not
through driver queries (NOT_RUN).

**Publication.** Nothing publishes early: the backend
returns bytes only after every frame is encoded in order
and the reassembler finishes clean; a cancellation at
either checkpoint (loop top, post-readback) returns an
error and zero bytes, so `jobs::execute` never drafts or
links an artifact for the cancelled generation. Late
publication by a stale writer is fenced by the existing
generation token (cancellation bumps it; `execute` rechecks
under the lock). The retry is a new ledger generation of
the same base intention — the cancelled record is never
rewritten, and its artifact file's absence is asserted on
disk, not inferred. A partial movie therefore cannot be
reported complete: the only complete path is the verified
receipt of generation `g2`.

**Trust.** The session assesses the live adapter before
rendering and refuses software devices by type or name —
proven live against an llvmpipe-only ICD, not just in unit
tests. Identity trust is inherited, not re-invented: profile
changes rotate the backend name and hence the job id, and
the idempotency-key conflict fires at submit, before any
render call exists. Dates are injected constants in the
spike driver, following the ledger's rules. The encoder is
an external executable discovered by name; it is not linked,
not bundled, and its absence is an explicit
`encoder_unavailable` failure — but note the corollary: the
movie bytes depend on the host ffmpeg build, so digests are
reproducible on this host across runs (proven), not promised
across ffmpeg versions. The job store directory defaults to
a per-process path under `target/` (overridable with
`SAI178_JOB_DIR`) so evidence runs never collide with a
user's long-lived store.

## Limits and honest NOT_RUN

- **Out-of-order GPU completions: NOT_RUN live** (unit-proven
  in `Reassembler`; live queue is FIFO by construction).
- **Hardware draw/mem­ory counters: NOT_RUN** — draws are
  submission-seam counts; no driver query is claimed.
- **Depth pass** is not part of the encode session (the
  existing adapter retains its depth pass); encode verifies
  RGB + ID only.
- **No MCP transport** for encode (explicit absence, DoD2).
- **`./scripts/gates.sh g0` FAILs at the base revision,
  independent of this change:** its fmt step flags the
  untouched `src/cinematic_project.rs` and its clippy step
  flags the untouched `src/effects/tests.rs:207`
  (`unnecessary_cast`, new toolchain lint). Both files are
  unmodified in this worktree (`git status` clean for them);
  every SAI-178 file is fmt- and clippy-clean (`cargo clippy
  --all-targets` reports only that pre-existing error after
  this change), and g0's pure-test step passes (350 lib
  tests). Fixing those two pre-existing findings is out of
  SAI-178 scope and should not be folded into this patch.
- **Spike lock sync:** `spike/Cargo.lock` gained `earcutr`
  because the base lock had drifted from the core manifest;
  `--locked` spike builds refused at base before SAI-178
  edits. No dependency was added by this task.
- Reproduction: `cargo build --release --offline
  --manifest-path spike/Cargo.toml`, then
  `./target/release/sai024-bevy-spike encode`
  (`SAI178_FORCE_NO_DEVICE=1` and the llvmpipe ICD env above
  for the negative controls). A fresh job directory is used
  per process by default under `target/`.
