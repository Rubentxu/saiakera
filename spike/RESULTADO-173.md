# SAI-173 — Choose a native quality profile from measured latency and memory

**Verdict: PASS for AC1–AC4 as measured below** (RTX 4060 Ti,
driver 620.85.02, Vulkan, DiscreteGpu; base revision
`3e1f640` + this change, uncommitted in the worktree for
supervisor review). The portable-CPU claim rests on the
core driver and the standalone example; every GPU claim
rests only on the live `profile` rows in
`spike/evidence/sai173-profile.jsonl`. No software-only
run is presented as GPU evidence. The recommendation is
advisory, bounded to its printed envelope, and grants no
publication authority and no universal speed claim.

First check (as briefed): a short native camera path over
the gallery at fixed 576x324 and declared quality, cold
then repeated hot — portable cold 7.91 ms, hot render
p50 5.80 ms / p95 7.59 ms (n=15); Bevy measured the same
way below.

## Files

| File | Change |
|---|---|
| `src/quality_profile.rs` (new) | Device-free core: `ProfileSpec` + digest, `FrameSample`/nearest-rank percentiles, `ProfileMeasurement` record, framing/stability/parity facts, `CapacityLimits` + capacity-bounded `recommend`, `unsupported_cases()` registry, shared encode phase, portable driver `measure_portable`; 10 unit tests |
| `src/lib.rs` | `pub mod quality_profile` + module doc bullet |
| `examples/sai173_quality_profile.rs` (new) | Executable portable-only measurement (JSONL rows, exit 2 only on failure) |
| `spike/src/profile.rs` (new) | Bevy GPU 3D driver: own headless session (SAI-178 session patterns reused read-only, not altered), per-phase timing (submit/queue/readback), ID-pass framing, VRAM/RAM sampling, parity + recommendation rows |
| `spike/src/main.rs` | `profile [cpu\|bevy\|both]` dispatch with the existing explicit-device guards (`SAI173_FORCE_NO_DEVICE=1` → limitation row, exit 2) |
| `spike/evidence/sai173-profile.jsonl` (new) | Final-binary combined-run evidence |
| `docs/quality-profile.md` (new) | English user docs: profiles, method, rule, registry, reference run |
| `scripts/gates.sh` | `quality_profile::` joins `G0_PURE_FILTERS` (SAI-178 precedent) |

No new renderer, no automatic GPU promotion, no new
dependency (spike lock untouched by this task; the
encoder stays the discovered external `ffmpeg`).

## Commands run (worktree sources; host cargo target dir)

| Command | Result | Duration |
|---|---|---|
| `cargo test --offline --lib quality_profile::` | PASS 10/10 | compile ~2m15s cold, exec 1.8s |
| `cargo run --release --offline --example sai173_quality_profile` | PASS exit 0 (first check; portable-only rows) | wall 3m00s incl. release compile |
| `cargo build --release --offline --manifest-path spike/Cargo.toml` | PASS | 3m52s cold, ~30–80s warm rebuilds |
| `sai024-bevy-spike profile bevy` (`SAI173_SAMPLES=5` smoke) | PASS exit 0 | ~2.7s execute |
| `sai024-bevy-spike profile both` (final binary → evidence file) | PASS exit 0, summary `pass` | 4.06s execute |
| `SAI173_FORCE_NO_DEVICE=1 … profile bevy` and `… profile both` | PASS (negative controls): `device_absent` row, exit 2, no device created | instant |
| `VK_ICD_FILENAMES=…/lvp_icd.x86_64.json … profile bevy` | PASS (negative control): `software_fallback_rejected`, 0 frames rendered, exit 2 | ~2s |
| `sai024-bevy-spike procedural` (regression) | PASS exit 0, parity Δ0 px at F72@500 | ~0.9s |
| `sai024-bevy-spike encode` (SAI-178 regression) | PASS exit 0, summary `pass`, picks exact | 8.6s |
| `sai024-bevy-spike capabilities` (regression) | PASS exit 0 | instant |
| `./scripts/gates.sh g1 quality_profile` | PASS: executed=10 | 101.77s |
| `cargo clippy --offline --lib --example sai173_quality_profile` | PASS (0 warnings in touched files after fixes) | — |
| `cargo clippy --offline --manifest-path spike/Cargo.toml` | only pre-existing warnings in untouched `src/encode.rs`; the one warning in new `profile.rs` fixed | — |
| `cargo fmt --check` | new files clean (formatted with rustfmt); pre-existing diffs remain in untouched `src/cinematic_project.rs` and spike `src/main.rs` (base state, not reformatted here) | — |

## Measurement (final evidence run, n=15 + 2 warmup)

Spec digest `bcc28865…f5baca5f9` (576x324, 256 instances,
seed 178, radius 6 m, camera `[0,3.4,12.5]→[0,0.8,0]`
FOV 38°, libx264 CRF 20 limited yuv420p).

| Phase | portable-cpu (p50/p95 ms) | bevy-gpu-3d (p50/p95 ms) |
|---|---|---|
| Cold load | 7.91 (build gallery 0.27 + first render 7.64) | 519.46 (construct 429.87 + allocate 1.16 + first update incl. upload 81.20) |
| Render/submit | 5.801 / 7.593 | 1.351 / 2.255 |
| Queue wait | unknown (no queue) | 0.208 / 0.617 |
| Readback | unknown (RAM-resident) | 0.799 / 1.244 |
| Production | 5.801 / 7.593 | 2.357 / 3.344 |
| Encode feed | 0.646 / 289.178* | 0.931 / 282.924* |
| Encode drain (once) | 32.37 | 33.04 |
| Total | 6.528 / 295.656* | 3.287 / 286.268* |

\* Encode p95 at n=15 is the maximum = the first frame's
encoder startup drain on both profiles (same declared
encoder); p50 is the comparable feed figure. This is why
the choice axis is production p95 (recorded in the basis).

- Geometry (both): 256 instances, 12 resident triangles,
  3072 logical, 24 resident vertices.
- Device (Bevy): NVIDIA GeForce RTX 4060 Ti, driver
  NVIDIA 620.85.02 (nvidia-smi), Vulkan, DiscreteGpu,
  assessed before rendering. Backend real:
  `bevy_gpu_3d_headless`. Fallback declared: none —
  software refused (negative control above).
- Memory: portable RAM peak 47,944 KiB staged in the
  combined process (standalone example process:
  30,620 KiB); Bevy RAM peak 477,096 KiB cumulative
  process VmHWM. VRAM host-wide sampled while live:
  1416 MiB used vs 1189 MiB baseline (Δ +227 MiB,
  declared `nvidia-smi` total-used method, not
  per-process accounting). Portable VRAM: unknown/not
  applicable (no device), named in `unknown_counters`.
- Framing: both 2/2 picks exact (`bay-192`@[288,296],
  `bay-183`@[202,291]); centroid error portable 2.46 px,
  Bevy 2.98 px (tolerance 8 px).
- Stability: 15/15 repeats hash-identical on both
  profiles (1 distinct hash).
- Parity (combined): 185558/186624 px agree, 1066
  disagree = 0.5712% (tolerance 1% declared a priori),
  cross-profile picks 2/2 → passed. RGB parity is
  **not** claimed (flat meshview vs lit PBR are declared
  different settings).
- Recommendation (final run): `bevy-gpu-3d`, envelope =
  radial gallery 256 instances / 3072 logical triangles /
  576x324 / digest above / n=15 / RTX 4060 Ti.
- Variance disclosed: four combined runs during this
  session gave Bevy production p95 4.010 / 13.353 /
  4.574 / 3.344 ms vs portable 7.632 / 7.730 / 7.705 /
  7.593 ms (host load average 24–76 from parallel
  agents' builds; one run chose portable-cpu). The
  portable figure is stable; the GPU figure is
  contention-sensitive. The recommendation is therefore
  bound to its run/envelope, exactly as designed.

## Acceptance criteria

**AC1 — both paths executed on authorized hardware where
available; device/driver/backend/fallback/settings/
geometry/RAM/VRAM/cold/hot/encode recorded. PASS (live).**
Portable path executed standalone (example) and inside
the combined spike run (cold build+first render, hot
n=15, same external encoder). Bevy path executed on the
DiscreteGpu RTX 4060 Ti (driver 620.85.02): adapter row
names device/driver/type, hardware assessed before
rendering, cold breakdown (construct/allocate/first
update incl. upload), per-phase hot samples
(submit/queue/readback), encode feed + drain separately,
RAM peaks (VmHWM) and host-wide VRAM delta with declared
methods. Settings (declared quality axes, incl. the
non-comparable shading/resolution axes) and geometry are
printed on every measurement row. Software fallback is
refused live (llvmpipe control): 0 frames, exit 2.

**AC2 — framing, temporal stability, subject parity,
coverage gaps; sample sizes, p50/p95, non-comparable
settings; recommendation only for verified limits.
PASS.** Framing 2/2 picks on both profiles (≤2.98 px vs
8 px tolerance); stability 1 distinct hash / 15 repeats
both sides; subject parity 0.5712% disagree vs declared
1% tolerance with picks 2/2. Sample sizes declared
(warmup 2 + n=15; nearest-rank p95 = max at this n,
stated). Non-comparable quality settings are named on
each row (flat vs lit PBR RGB; per-call surface
resolution inside portable render_ms vs resident GPU
session). `recommend` issues `bevy-gpu-3d` only inside
the printed envelope and only when hardware was
assessed, checks pass, limits fit, and production p95
wins on that same run; unit tests pin the refusal paths
(software device, failed parity, over-budget, digest
mismatch).

**AC3 — GPU-absent stays NOT_RUN; no over-allocation;
portable preserved; no publication/universal claim.
PASS.** Forced absence exits 2 with `device_absent`
before any device exists (both `bevy` and `both`);
`recommend` with no Bevy measurement chooses portable
and records `bevy-gpu-3d: NOT_RUN`. Nothing about the
portable path changes: no router, no promotion, no
default switch — the recommendation is a data record.
VRAM reading is host-wide and labeled as such; counters
that do not exist are `unknown`, never zero. The
registry declares `universal-speed-or-publication-claim`
unsupported.

**AC4 — original two-profile comparison retained;
capabilities identified separately; phases separated;
unknowns as unknown; no future-2D requirement, no
ordering of unequal outputs. PASS.** Profiles are
identified by capability (`cpu-analysis` vs `gpu-3d`),
workload (radial gallery 256) and real device (none vs
RTX 4060 Ti) on every row. GPU 2D appears only as the
excluded registry case (`gpu-2d-comparison`, NOT_RUN,
separate workload) — never measured, never ordered.
Upload (cold first-update 81.20 ms GPU / build 0.27 ms
portable), queue (0.208/0.617 ms GPU; unknown portable),
readback (0.799/1.244 ms GPU; unknown portable) and
encode (feed p50 + drain) are reported separately.
Digest-mismatched measurements are refused ordering by
construction and by unit test.

## Definition of done

- **DoD — reproducible experiment recorded; NOT_RUN
  marked; evidence left as executable code. PASS.**
  Revisions: base `3e1f640` + this uncommitted change
  (supervisor commits). Inputs: `ProfileSpec::gallery_256`
  digest above. Observations: this report +
  `spike/evidence/sai173-profile.jsonl` (final binary).
  Limits and decision: envelope + registry above.
  Executable measurement ships in-repo: core module +
  `sai173_quality_profile` example + spike `profile`
  mode, documented in English in
  `docs/quality-profile.md`. Regression rides the
  existing selector: `quality_profile::` in
  `G0_PURE_FILTERS`; `gates.sh g1 quality_profile` PASS
  (executed=10); spike `procedural`/`encode`/
  `capabilities` regressions PASS. Supervisor contrast
  requested on the envelope and the variance disclosure.

## Auto-review — resources, authority and trust

**Resources.** The Bevy session allocates one shared
mesh, one shared RGB material, 256 ID materials (one
per picked identity) and two 576x324 targets plus one
reused readback buffer — counted and printed, not
assumed. Frames are stored (15 × 747 KiB RGBA ≈ 11 MiB)
only so encode timing stays separable from production;
sample count is spec-bounded (≤600). RAM peaks are the
process VmHWM high-water mark (cumulative in `both`
mode — portable reads its stage peak before the GPU
session starts; the Bevy figure is the combined-process
peak, labeled as such). VRAM is a host-wide total from
`nvidia-smi` while the session is alive: it includes
driver/context residency and any other host GPU use, so
the +227 MiB delta is an upper-bound host reading, not
a per-process allocation claim. Draws are
submission-seam counts (visible entities × passes),
named `*_submitted`, never driver counters.

**Authority.** Nothing publishes: there is no job, no
router and no default change. `recommend` returns a
record; a caller must still choose, and the portable
path remains compiled and measured independently
(example + `profile cpu` need no device). The one
run that chose portable under contention is retained
in the variance disclosure rather than edited away —
the mechanism recommending against the GPU when the
host is saturated is the honest behavior AC2/AC4 ask
for.

**Trust.** The GPU session assesses the live adapter
with the SAI-178 core rule before rendering (llvmpipe
control proves refusal on this host, not just in unit
tests). Both drivers share one spec digest, one pick
selection, one encode phase and one camera rule, so
the comparison cannot quietly mix workloads. Known
non-comparabilities are declared on the rows (shading,
per-call vs resident resolution, staged RAM): RGB
parity is explicitly not claimed; identity parity is
measured. The encode p95 is dominated by first-frame
ffmpeg startup on both profiles — declared, and the
reason the choice axis is production p95 while total
still gates capacity.

## Limits and honest NOT_RUN

- **GPU 2D comparison: NOT_RUN** (separate capability/
  workload; excluded from ordering by construction).
- **Cross-device transfer: NOT_RUN** — envelope bound
  to RTX 4060 Ti-class evidence on this host/run.
- **Out-of-order GPU readback timing: NOT_RUN live**
  (FIFO queue; logic unit-proven in `headless_encode`).
- **Hardware draw/VRAM-per-process counters: unknown**
  by declared method (submission-seam draws; host-wide
  `nvidia-smi` total).
- **Encoder absence** would make encode NOT_RUN
  (`encoder_unavailable`); on this host ffmpeg 9.0.2 /
  libx264 was discovered and used by both profiles.
- **Host contention variance** (see above): Bevy
  production p95 moved 3.3–13.4 ms across runs under
  parallel-agent load; re-measure on a quiet host
  before quoting a figure outside this envelope.
- **`gates.sh g0` not run to completion:** at base it
  already fails on pre-existing fmt findings in
  untouched files (SAI-178 report); this change adds
  its filter to the same list and proves execution via
  `g1` (10 tests) instead of folding unrelated fixes in.
- Reproduction: build spike + example from this tree,
  then `profile both`; negative controls as in the
  commands table. Evidence rows are from the final
  binary of this change (host cargo target dir);
  timings will differ per run — digests, geometry,
  framing and parity identities are the stable claims.

