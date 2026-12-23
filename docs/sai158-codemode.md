# Isolated Code Mode + host broker (SAI-158)

Optional connector behind the `opensandbox` feature
(`saiakera::codemode`), on top of the SAI-157 OpenSandbox
adapter (`docs/opensandbox-local-setup.md`). A model-authored
TypeScript composition runs inside a disposable, digest-pinned
Node guest and may call only the SDK subset its host grant
advertises, through a host broker. The host never evaluates
guest code. With Code Mode unused, the direct query and the
fixed recipes (`sai.compare`, `orrery-compare`) work exactly as
before, and no Cloudflare account or service is involved.

## Architecture

| Piece | Where | Contract |
|---|---|---|
| Guest | Node image `@sha256:92161bd4…` (v26, type stripping) in OpenSandbox, non-root uid 10001 | Runs the `.ts` snippet + host-written `sdk.ts` shim. Node's filesystem/process/network powers exist inside the guest but reach nothing: no mounts, no credentials, no host routes except the broker. |
| Snippet delivery | `execd` argv payload (JSON map) → `node -e` bootstrap writes `/tmp/sai158/{sdk.ts,snippet.ts,package.json}` mode 0600 | No project mount, no shell. The snippet is transported, never evaluated host-side. |
| Broker | Host process (library thread), ephemeral port, owned by `run_code_mode` | One route: `POST /invoke`. Validates token, envelope schema, replay, revision, grant, profile, then charges the shared parent budget and measures natively. Shutdown returns the authoritative `BrokerSnapshot`. |
| Egress | Sidecar `defaultAction: deny` + exactly one allow rule `{target_ip, broker_port}` (`NetworkStance::BrokerOnly`, read-back proven before execution) | The guest's only dialable destination is the broker. External/direct-IP/other-port probes are refused/dropped (live-tested). |
| Auth | Per-session generation token (128-bit, `X-Sai158-Token`) + strictly increasing `seq` + single-use `nonce` | Replay and cross-generation reuse reject. The token is session-scoped and worthless after shutdown; it is not an OpenSandbox or provider credential. |
| Parent budget | `OperationRegistry` keyed by the broker-minted `parent_operation_id` | Every dispatch — retries, format/profile changes, nested `inspect` reads — charges the same allowance. Guest-supplied `operation_id` is an unknown field and rejects; omitted ids change nothing. |

### Why the broker binds `0.0.0.0` (not loopback-only)

On this rootless-Docker deployment the guest dials
`host.containers.internal` (`169.254.1.2`), which slirp delivers
to the host's LAN-facing stack — verified live: a loopback-only
bind returns `ECONNREFUSED` from the guest, a wildcard bind
connects. The listener is therefore wildcard-by-default
(`CodeModeSpec::broker_bind_ip` can pin an interface IP where
the deployment allows), ephemeral-ported, short-lived, and
authenticated per dispatch. Operators who can route guest →
loopback should pin `127.0.0.1`.

### Read-back honesty

For the broker-only stance the sidecar read-back reports
`mode: "enforcing"`, `enforcementMode: "dns"` (it reports
`dns` for deny-all too on this deployment), while packet
behaviour is enforced: the admitted port connects, sibling
ports on the same IP are refused, external IPs time out. The
admission proof here is structural — deny default plus exactly
the one broker rule, nothing wider — recorded verbatim on the
session evidence, with the live tests exercising the packet
behaviour. (SAI-157's deny-all validator is unchanged.)

## Wire contract (summary)

Request envelope (unknown keys reject at every level):

```json
{"v":1,"seq":3,"nonce":"…","fn":"compare","revision":"…","args":{…}}
```

Functions (grant-filtered; `review` exists in the registry but
is ungranted by default → `missing_grant`):

- `discover` → `{project_id, revision, operations[]
  {name, signature}, typescript, heights_m, yaws_deg, goals,
  variants_limit, budget}` — signatures projected from the same
  grant + discovery registry, only for granted functions.
- `compare {candidates:[{yaw_deg,height_m}], goals, limit,
  images:0}` → compact per-height attempts (candidate tuples:
  id, eligible, worst fraction/frame, occluded/measured frames,
  satisfied goals, evidence `ref`), picks, totals, budget view.
  No pixels, no images (`images != 0` rejects), no paths.
- `inspect {ref}` → one stored candidate tuple (nested read,
  charged to the same parent).
- `submit {summary, evidence_refs?, chosen?}` → validated
  proposal receipt (`provenance: guest_authored_unmeasured`).
  Unknown fields — including any `verdict`/`measured` claim —
  reject; references must resolve in the host store.
- `overlay {positions:[ids], images:0}` (SAI-180, only when
  the grant carries an overlay profile) → compact measured
  label positions over one host-held base frame: covered
  protected-subject pixels per predeclared position, `clear`
  picks, and opaque `sai-overlay-detail/v1:` references
  resolvable through `inspect`/`submit`. The third declared
  position is a reserve with the same complete-miss discipline
  as the reserve height. See `docs/sai180-overlay-journey.md`.

Media operations (SAI-237): a grant may bind host media work
via `CodeModeGrant::with_media_binding` — an observed catalog
snapshot plus an executor closure over the existing job
contract (`media_recipe::execute_recipe_plan`). The guest
then composes, in order:

- `media_discover {query?, kind?, limit?, offset?,
  recipe_id?, model?, authorized?}` → one bounded catalog
  page (guest cap 20 entries, presence axes separate) plus,
  when `recipe_id` is named, its readiness summary. Without
  an observed snapshot every axis stays `unknown` with a
  `media_catalog_not_observed` diagnostic; nothing is
  invented and nothing is installed.
- `media_prepare {recipe_id?, prompt, model, …}` → the
  digest-bound plan identity (evidence `ref`, plan/workflow/
  template digests, requirements summary). Compilation is
  host-side and submits nothing; the bound workflow never
  crosses to the guest. Prompt/key lengths are bounded.
- `media_submit {ref, idempotency_key, authorized?}` →
  charges one variant against the shared parent allowance,
  then executes the prepared plan through the bound executor
  (the SAI-225 job contract over the host-adopted endpoint).
  The guest supplies no endpoint, store, quota or credential.
- `inspect {ref}` on a media reference → the compact media
  fact (`prepared`/`submitted`, job id/state, prompt and
  image digests), also citable from a `submit` proposal.

No broker function provisions or activates an environment:
`media_install`, `install`, `activate` and friends are
`unknown_function`, ungranted media functions are
`missing_grant`, and a grant without a media binding hears
`media_not_configured`. Expired time budgets, exhausted call
or variant allowances and cancellation reject media
dispatches with the same stable codes as every other
function, charging nothing further.

Variant profile and the reserve batch (AC7/AC8): the grant
advertises heights (default `[1.0, 1.3, 1.6, 1.9]`) and yaws
(`[180, -180]`). A compare dispatch charges variants against
the shared allowance (default 8) before measuring. The fourth
height is a reserve: it may be requested only as its own
batch, once, after a single dispatch covering the full first
profile completed with a complete `no_match`. Review,
incomplete, partial coverage, stale revision, cancellation,
deadline, transport failure or an exhausted allowance never
unlock it — the broker enforces this, not the guest. Heights
are applied host-side to the scene/shot camera eyes and path
keys of a document clone, then measured by the existing
`evaluate_compare` — the installed recipe's semantics, counts
and evidence handles unchanged.

## Running

```text
SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
  cargo test --features opensandbox --test sai158_codemode -- --nocapture
```

The broker listens in the test process's network namespace;
under this workspace's tool sandbox that namespace cannot route
guest → host, so live runs use the host namespace (escalated
tool runs). In production the broker is the product's host
process and no such split exists. Without an endpoint the live
tests assert `NOT_RUN` and pass; offline core tests
(`tests/sai158_offline.rs`) cover the broker gates with no
sandbox.

## Limits (honest)

- Guest compute is bounded by the execd command timeout and
  the sandbox wall-time; a non-terminating snippet is killed
  by execd, and cleanup is confirmed before the outcome
  returns (or recorded `pending_reconciliation`).
- `with_eye_height` sets eye/path-key heights; authored-orbit
  shots keep their orbit (documented no-op for that mode).
- The broker is sequential per connection thread pool; it is
  sized for one composition, not a serving farm.
- `enforcementMode` read-back strings are recorded, not
  trusted; see "Read-back honesty" above.
