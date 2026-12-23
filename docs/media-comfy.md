# Headless ComfyUI images through the job contract (SAI-225)

ComfyUI stays an external Python process. Saiakera executes one
small image workflow against an **existing local endpoint** and
publishes the result through the existing job store — states,
quota, idempotency, grants, fencing and cancellation are all
`src/jobs.rs` (SAI-159/214/221); there is no new scheduler, no
tracker and no frontend. Managed installation of ComfyUI is
SAI-232 (P02), not this slice.

## Adoption (read-only)

Endpoint resolution: `--endpoint`, else `SAIAKERA_COMFY_ENDPOINT`,
else `http://127.0.0.1:8188`. Loopback HTTP only (the adapter
speaks no TLS; remote/HTTPS/userinfo/path endpoints are refused
with `comfy_unprotected_transport`). Nothing installs, spawns or
mutates the server.

```text
saiakera media doctor [--endpoint=URL] [--timeout-ms=N]
```

GET probes only (`/system_stats`, `/object_info`); the report
(`saiakera.comfy-doctor.v1`) is data with exit 0 whether the
server is `available`, `unavailable` or `incompatible`, so an
absent ComfyUI never affects the base installation.

## Rendering

```text
saiakera media image STORE --prompt=TEXT [--negative=TEXT]
  [--model=NAME] [--seed=N] [--steps=N] [--cfg=N]
  [--width=N] [--height=N] [--workflow=FILE]
  --idempotency-key=K --expires=YYYY-MM-DD [job flags]
```

The built-in workflow is one checkpoint text-to-image graph
(load → encode ± → sample → decode → save) in ComfyUI API
format, parameterized by `{{saiakera.*}}` sentinels. `--workflow`
supplies a custom API-format file (bounded to 1 MiB). Output is
the jobs view + receipt + artifact handle plus `comfy` evidence
(server version, prompt id, workflow digest, duration, image
digest). `job status` / `job cancel` work on media jobs;
`job run DIR JOB --comfy-endpoint=URL` resumes one from its
sidecar; `job submit --backend=comfy-image-v1+...` with
`--comfy-prompt` etc. is the equivalent submit surface.

Identity binding (no ledger schema change):

| Material | Bound in |
| --- | --- |
| workflow template bytes | `base_revision` (full digest) + backend `wf-` prefix |
| prompt/negative/model/cfg | backend `mt-` fingerprint + sidecar |
| seed/steps/width/height | shared input (`frame/count/fps/end_cm`) + input digest |
| endpoint | sidecar only (not identity: a moved server is explicit) |

V1 limit: the shared input caps the seed at `0..=65535`.

## Failure semantics (the point of the slice)

- **Absent before submit** (`comfy_backend_unavailable`,
  `comfy_model_missing`, `400` → `comfy_prompt_rejected`):
  the job fails terminally; nothing was queued (catalog check
  precedes the POST) and quota is released.
- **Ambiguous after submit** (disconnect mid-POST, failed
  search, exhausted polls): `outcome_unknown` with
  `comfy_submit_ambiguous` in the message. The job stays
  `unknown`, keeps its quota, and resumes by **reconciliation**:
  every (re)submit first searches queue+history for the
  deterministic client id (or an identical graph) and adopts
  the found prompt. The POST is never blindly resent.
- **Cancellation is scoped.** `job cancel` stops local polling
  via the SAI-221 watcher; the adapter never calls the global
  `/interrupt` (nor `/free`), so a shared server's other work
  is untouched. The abandoned prompt may finish server-side,
  unread and unpublished.

Server history is in-memory upstream: restarting ComfyUI loses
it, and a search against a restarted server legitimately finds
nothing and submits fresh (the old execution died with the
process). History search is bounded (16 MiB); on a long-lived
server whose history outgrows that, resume reports ambiguous
instead of submitting blindly.

## Evidence

`evidence/sai225-comfy-real.json` records the real local run
(pinned ComfyUI v0.49.3 + SD1.5 checkpoint on an RTX 4060 Ti:
version, duration, digests) next to the mock-contract leg in
`tests/sai225_comfy.rs`. The two legs are reported separately;
the mock never stands in for the real image.
