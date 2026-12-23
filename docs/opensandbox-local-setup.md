# OpenSandbox local setup (SAI-157)

Optional adapter: `saiakera::sandbox` behind the `opensandbox`
feature. It runs one pinned recipe in a real disposable
OpenSandbox session and returns bounded candidate data. Nothing
here affects the offline native recipes: with no endpoint
configured the adapter reports a precise `NOT_RUN` diagnosis.

## Operator server (disposable, loopback)

The integration tests were exercised against the official server
(`opensandbox-server` 1.3.1 via `uvx`) on loopback only:

```toml
# sandbox.toml (essentials)
[server]
host = "127.0.0.1"
port = 18099
max_sandbox_timeout_seconds = 86400

[runtime]
type = "docker"
execd_image = "opensandbox/execd:release-1.3.0"

[storage]
allowed_host_paths = ["/tmp/osb-probe"]   # never the project tree

[store]
type = "sqlite"
path = "/tmp/osb-probe/opensandbox.db"

[docker]
network_mode = "bridge"          # required for egress sidecar
port_range_min = 40000
port_range_max = 60000
pids_limit = 4096                # server-side process cap per guest

[egress]
image = "opensandbox/egress:release-1.3.0"
mode = "dns+nft"
```

`mode = "dns"` alone is **not** sufficient: on a dns-only
deployment the adapter proves (read-back `enforcementMode:"dns"`,
raw-IP TCP connect succeeding under deny-all) that direct-IP
egress bypasses the filter, and refuses to run guest code
(AC3). Packet-level enforcement (`dns+nft`) is required.

Launch (non-interactive acknowledgement of the keyless loopback
mode; set `[server] api_key` for anything beyond a disposable
local probe):

```sh
cd /tmp/osb-probe
OPENSANDBOX_INSECURE_SERVER=YES \
  uvx opensandbox-server --config /tmp/osb-probe/sandbox.toml
curl http://127.0.0.1:18099/health    # {"status":"healthy"}
curl http://127.0.0.1:18099/version   # {"version":"1.3.1"}
```

## Pinned guest image

Resolve the digest on the operator node and pin it in the recipe;
tag-only references are refused by the adapter:

```sh
docker pull python:3.12-slim
docker inspect python:3.12-slim --format '{{json .RepoDigests}}'
# docker.io/library/python@sha256:c0f2c86bffc717a7b42cb53ff6022ff5f51f25f355ef496fca4b06b316e78fcd
```

## Run the evidence suite

```sh
SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
  cargo test --features opensandbox --test sai157_opensandbox -- --nocapture

# Runnable consumer example:
SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
  cargo run --features opensandbox --example sai157_opensandbox
```

Optional: `SAI157_OPENSANDBOX_API_KEY` sends `X-API-Key`.

## What is enforced, and honest limits

- Admission before any guest code: recipe digest verified
  unchanged, image pinned by `sha256:` digest, non-root uid/gid,
  finite cpu/memory/wall-time, protected transport (loopback HTTP
  or nothing — this adapter does not terminate TLS), server
  `/health` + `/version`, diagnostics backend match.
- One origin per request, re-proven at every redirect hop
  (SAI-196): a logical request is granted exactly the origin it
  was addressed to (scheme + host + effective port, loopback
  HTTP). A redirect to any other origin — different port, host,
  scheme, or a userinfo-bearing authority — is refused with
  `opensandbox_unapproved_redirect` *before* connecting, so the
  API key, request bodies and exec headers are never forwarded
  outside the grant. Same-origin redirects (relative or absolute;
  307/308 preserve method and body) keep local-proxy behaviour
  working and are covered by fake-transport tests.
- Streaming caps under one absolute deadline (SAI-196): response
  heads (64KiB), decoded JSON bodies (1MiB) and guest exec
  streams (per-stream recipe caps, 1MiB per line, wire cap with
  declared truncation) are limited *while reading* — the raw
  response is never buffered whole first. One deadline spans
  connect, redirect hops, body reads and cleanup confirmation.
- Effective network control: after creation the adapter reads the
  policy back from the egress sidecar and requires
  `status:"ok"`, `mode:"deny_all"`, `defaultAction:"deny"` **and**
  packet-level `enforcementMode` (contains `nft`) before
  executing. Verified live both ways (2026-12-22): a `dns`-only
  deployment let a raw-IP TCP connect succeed in 0.01s under
  deny-all (explicit IP/port deny rules included) and the adapter
  refused; a `dns+nft` deployment blocked external DNS, direct-IP,
  metadata and internal destinations at connection level (timeouts,
  plus zero hits on a host-side internal listener).
- Limits observed in-guest via cgroups: `memory.max` (512Mi),
  `cpu.max` (500m), `pids.max` (4096, server `[docker] pids_limit`
  — not a per-sandbox API key on this server).
- Storage quota: the recipe may request `disk`, but this node's
  overlay2 driver cannot enforce writable-layer quotas, so the
  server rejects creation. The adapter surfaces that rejection;
  it never claims a storage limit it cannot prove. Re-run on an
  XFS+pquota (or equivalent) node to enable it.
- No host project mounts, no secrets, no docker socket and no GPU
  devices are offered to the guest by this adapter (verified in
  the integration probes).
- Cleanup: every path (success, refusal after create, cancel,
  expiry) ends in a recorded state — `confirmed` only after the
  server answers 404, otherwise `pending_reconciliation`.
