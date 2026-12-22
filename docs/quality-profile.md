# Native quality profiles (SAI-173)

Choose between Saiakera's two native profiles — the
portable CPU path and the optional Bevy GPU 3D path —
from measured latency and memory on one declared
workload. The measurement is reproducible code, not a
prose claim: a device-free core module
(`saiakera::quality_profile`), an executable example, and
a headless Bevy driver in the spike produce the same
record shape (`saiakera.quality-profile.v1`) on both
sides.

## The two profiles

| Axis | `portable-cpu` | `bevy-gpu-3d` |
|---|---|---|
| Capability | CPU analysis | GPU 3D |
| Backend (real) | `native_cpu_meshview` (device-free mesh view) | `bevy_gpu_3d_headless` (SubApps, Vulkan on this host) |
| Device requirement | none | hardware GPU, assessed before rendering |
| Fallback | is the preserved path; no device fallback implied | none: a software adapter (`Cpu`/llvmpipe) is refused before any frame renders |
| Quality settings (declared, non-comparable axes named) | flat material color; surface resolution runs per render call and is inside `render_ms` | lit `StandardMaterial` PBR, shadows off, `Tonemapping::None`, `Msaa::Off`; resident mesh/material, transforms set once |
| Encode | identical declared encoder on both profiles (external ffmpeg `libx264`, CRF 20, limited-range YUV 4:2:0) — the encode axis is comparable, production axes are stated per phase | same |

A future GPU 2D path is a separate capability under a
separate workload. It is identified separately wherever
it is measured and is **never ordered** against the CPU
analysis or GPU 3D profiles here; no such ordering is
made or implied by this comparison.

## Declared workload (one spec, both profiles)

`ProfileSpec::gallery_256()` (digest
`bcc28865cee38395ac75c764f3da2fafea50771dc47d33dfd863404f5baca5f9`
on the reference host): 576x324 fixed output, the
256-instance radial gallery (SAI-167; seed 178, radius
6 m, one resident 12-triangle prototype, 3072 logical
triangles), camera eye `[0, 3.4, 12.5]` → target
`[0, 0.8, 0]`, vertical FOV 38°, static pose, 2 warmup
frames discarded, 15 timed hot samples. Every spec
field enters the digest printed on each measurement
row; unequal digests are never ordered.

## Running it

```bash
# Portable only (no device, no spike build):
cargo run --release --locked --example sai173_quality_profile

# Both profiles + subject parity + recommendation:
cargo build --release --offline --manifest-path spike/Cargo.toml
./target/release/sai024-bevy-spike profile both   # sub-modes: cpu | bevy | both

# Negative controls:
SAI173_FORCE_NO_DEVICE=1 ./target/release/sai024-bevy-spike profile bevy   # exit 2, device_absent
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json \
  ./target/release/sai024-bevy-spike profile bevy                          # exit 2, software_fallback_rejected
```

Output is JSONL: `spec`, `adapter`, one `measurement`
row per profile, `pick` rows, `parity` and
`recommendation` rows (combined runs), `unsupported`
rows (the declared registry, see below), `summary`.
`SAI173_SAMPLES` / `SAI173_WARMUP` override the sample
counts for quick checks; the effective digest is always
printed.

## What is measured, per phase

Cold load (build/construct + first frame/upload, with a
breakdown), then hot samples with phases kept separate —
**upload** (cold breakdown; per-frame on the portable
path the build is the residency point), **queue**
(device poll wait; unknown on the portable path, where
no queue exists), **readback** (copy + map + padded-row
strip incl. map wait; unknown on the portable path,
where frames already live in RAM), **encode** (per-frame
stdin feed to the external ffmpeg plus one final drain).
Percentiles are nearest-rank (index
`ceil(p/100 · n) − 1`); with the declared n=15 the p95
sits at the maximum — read it as such. A phase that was
not measured summarizes to zero samples with `None`
percentiles and is named in `unknown_counters`, never
zero-filled.

Framing: the SAI-178 pick rule (nearest projected
centre + one >80 px away) sampled in each profile's own
ID observation, centroid error against projection
(tolerance 8 px). Temporal stability: repeated identical
poses must hash-identical. Subject parity (combined
runs): per-pixel agreement of the two ID observations
under the same camera (tolerance ratio 0.01, declared);
RGB is deliberately not compared because the shading
settings differ by declaration. Memory: process RAM peak
(`/proc/self/status` VmHWM) and, on the GPU profile, the
host-wide `nvidia-smi` total-used VRAM sampled while the
session is alive (baseline 1189 MiB → 1416 MiB on the
reference host; declared method, host-wide — not
per-process driver accounting).

## Recommendation rule

`recommend` is advisory data, not a router: no
automatic promotion, no publication authority, and the
portable path is never replaced by a measurement. The
Bevy GPU 3D profile is chosen only when a hardware
device was assessed, framing/stability/parity pass, both
profiles fit the declared capacity limits (instances,
logical triangles, total-p95 budget — declared per run,
not universal), and its **production** p95 (render +
queue + readback) beats the portable path's on the same
spec. Production is the choice axis because the encode
feed runs through the identical declared encoder on
both profiles and its first-frame startup drain would
otherwise swamp the production difference at n=15;
total (incl. encode) still gates the capacity limits.
Otherwise the portable profile is chosen when it fits;
when neither fits, no choice is issued and the portable
path remains the preserved fallback. Every
recommendation prints its verified envelope (workload,
geometry, output, spec digest, sample count, device)
and its NOT_RUN bounds.

## Unsupported / NOT_RUN registry

Declared in `quality_profile::unsupported_cases()` and
printed on every run:

| id | capability | status |
|---|---|---|
| `gpu-absent-bevy-comparison` | gpu-3d | NOT_RUN where no hardware GPU exists; portable preserved |
| `software-adapter` | gpu-3d | unsupported: refused before rendering |
| `gpu-2d-comparison` | gpu-2d | NOT_RUN here: separate capability/workload, never ordered |
| `universal-speed-or-publication-claim` | both | unsupported: timings grant neither |
| `vram-counter-unavailable` | gpu-3d | unknown where no reading exists |
| `out-of-order-readback-live` | gpu-3d | NOT_RUN live (FIFO queue; logic unit-proven in SAI-178 core) |
| `transparent-actor-id-parity` | both | unsupported: ID parity requires opaque actors |
| `encoder-absent` | both | NOT_RUN (`encoder_unavailable`, no substitute) |
| `cross-device-transfer` | both | NOT_RUN until re-measured on that device |

## Reference run (this host, final evidence)

RTX 4060 Ti (driver 620.85.02, Vulkan, DiscreteGpu),
`spike/evidence/sai173-profile.jsonl`, base revision
`3e1f640` + this change. Combined runs are repeatable
but sensitive to host contention (parallel builds on
this machine moved the Bevy production p95 between
~3.3 ms and ~13.4 ms across four runs; the portable
p95 stayed ~7.6–7.7 ms) — the recommendation is bound
to its run, which is the point of the envelope.

| | portable-cpu | bevy-gpu-3d |
|---|---|---|
| Cold load | 7.91 ms (build 0.27 + first render 7.64) | 519.46 ms (construct 429.87 + allocate 1.16 + first update/upload 81.20) |
| Production p50 / p95 (n=15) | 5.801 / 7.593 ms | 2.357 / 3.344 ms (submit 1.351/2.255 + queue 0.208/0.617 + readback 0.799/1.244) |
| Encode feed p50 (p95 = first-frame encoder startup) | 0.646 ms (289 ms) | 0.931 ms (283 ms); final drain ~33 ms both |
| RAM peak | 47,944 KiB staged in combined process (30,620 KiB standalone example process) | 477,096 KiB cumulative process peak |
| VRAM | none (no device) | 1416 MiB host-wide used vs 1189 MiB baseline (delta +227 MiB, declared method) |
| Framing / stability | 2/2 picks, 2.46 px max error; 1 distinct hash in 15 | 2/2 picks, 2.98 px; 1 distinct hash in 15 |
| Parity (combined) | 185558/186624 px agree (0.5712% disagree, tolerance 1%), picks 2/2 | same combined row |

Recommendation of that run: `bevy-gpu-3d`, bounded to
the printed envelope (256 instances, 3072 logical
triangles, 576x324, digest above, n=15, RTX 4060 Ti).
Related: SAI-105 (separate guarantees framing), SAI-167
(gallery workload), SAI-178 (encode session, reused
read-only; its out-of-order and slot logic stay
unit-proven there).

