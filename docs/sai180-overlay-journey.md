# Timed-overlay revision journey (SAI-180)

One installed-consumer journey that revises a single label on
a timed board through both production routes — the reviewed
fixed invocation and an authorized isolated Code Mode
composition (SAI-158 broker) — under one compute budget, with
the existing job API (SAI-171) publishing the recomposite.
No new broker, no new MCP tool, no new engine: the only new
binding is the broker's `overlay` function over the host-held
base frame of one board panel.

## The correction

The eight-panel board (SAI-177 storyboard over the installed
orrery plan, requested over MCP stdio through the
`orrery-animatic` recipe) carries one panel whose label
crosses the protected subject marker on its timed frame. The
guest/host strategy tries predeclared label positions against
that marker:

- `pos-a` and `pos-b` (first batch, two internal comparisons)
  both cross the marker — a complete miss.
- `pos-c` (reserve) is reachable only after that complete
  miss, as its own batch, once. It clears the marker.

The same deltas are reproduced by the fixed route: one
reviewed wire-plan invocation (the `storyboard -` shape)
edits the panel's caption, and the direct host measurement
of `pos-c` mints the identical evidence reference the broker
mints inside the guest session.

## Routes and identity

| Concern | Fixed route | Isolated route |
|---|---|---|
| Board | `orrery-animatic` over MCP stdio (8 ranges) | same board, host-resident profile |
| Correction | one wire plan with one caption edit | guest strategy over `overlay` |
| Measurement | `measure_overlay_position` direct | broker dispatch, same function |
| Evidence ref | `sai-overlay-detail/v1:pos-c:<digest>` | identical string, guest-inspected |
| Choice authority | trusted client edits the panel | guest submits an unmeasured proposal; the trusted client chooses explicitly afterwards |

Operation scope never widens: one parent operation id per
composition charges every child call (discover, overlay,
inspect, submit), the variant allowance covers all three
positions, and the guest cannot supply an operation id.

## Forced stops (AC3)

Each stop spends no second allowance and widens nothing:

- Incomplete base mask: every position measures
  `incomplete`, picks stay empty, and the reserve never
  unlocks (`second_batch_not_allowed`, zero variants charged
  by the refused dispatch).
- Expired handle: rotating the document expires minted
  overlay references (`stale_detail_reference` on inspect,
  `foreign_evidence` on submit); a published job artifact
  past `expires_on` refuses `handle_expired`.
- Replayed keys: a replayed broker envelope rejects
  `replay_detected` charged once; a replayed job idempotency
  key with the same intention coalesces (one reservation),
  with a changed bound field it conflicts
  (`idempotency_conflict`).
- Read-only job grant: `status_only` cannot submit.
- Disabled isolation: without the `overlay` grant the
  function refuses `missing_grant` explicitly, and the fixed
  recipes plus the direct host measurement keep working with
  no sandbox at all.

## Trusted recomposite (AC4)

Under a separate production job grant, the trusted client
applies the caption edit and recomposites only the affected
sample: the finish caption composite over the reused base
control ids (no new still draws, no physics), published as
one job artifact for that sample. Verified: one final
artifact whose digest matches its handle, unchanged world
digest and source revision, zero new physics calls, zero
unrelated full-shot renders (the counting backend records
exactly one render, for the affected sample). Evidence is
reported independently: measured (caption pixels covered,
artifact digest, world digest), skipped (physics, other
panels, unrelated renders), unsupported (`NOT_RUN` below).

## Counters (AC5)

Captured separately, never blended: MCP exchanges and
request/response bytes, broker calls by function and
variants charged, samples measured, pixel reads over the
base ids, encodes (zero on the board and overlay paths;
one materialization in the cache probe), cache hits (the
warm storyboard repeat), and startup (MCP initialize
latency; live composition wall time). Genuine model tokens
are `NOT_RUN`: no telemetry exists on this path, and none is
invented. This journey runs apart from the SAI-174
denominators. A mock certifies nothing here: the live test
uses real MCP stdio, a real disposable OpenSandbox session
(digest-pinned Node guest, broker-only egress), and the
existing job API; it asserts `NOT_RUN` without an endpoint
and zero surviving sessions after every run.

## Running

```text
cargo test --features opensandbox --test sai180_overlay_journey -- --nocapture
cargo test --features mcp,opensandbox --test sai180_overlay_journey sai180_ac1_mcp -- --nocapture
SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
  cargo test --features opensandbox --test sai180_overlay_journey sai180_ac2_live -- --nocapture
```

The live run needs the host network namespace (guest to
broker routing), exactly like SAI-158.
