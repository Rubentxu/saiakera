# Distribution proposal (not implemented)

Use distribution-first-release and PipelineK local CI. Do not introduce a parallel GitHub Actions workflow. Confirm license before redistribution.

## Portfolio
- CLI: GitHub Releases archives for Linux x86_64 first; Linux arm64, macOS and Windows only after native smoke tests. Build locked with MCP feature. Include binary, license/NOTICE, quickstart, schema and small self-contained examples. No private backlog, secrets or internal evidence.
- Rust SDK: pinned Git dependency initially; crates.io after license, API and package metadata are ready and publish=false deliberately changed. Test external consumer.
- Skill: independently installable saiakera-authoring in agent-skills; no bundled binary.
- OCI, Homebrew, WinGet and Nix later when demand justifies maintenance.

## Candidate and release
Resolve revision/version, build once per target, package allowlist, SHA256SUMS, SBOM, build provenance, signature if signing infrastructure exists. Verify extracted bytes without Rust or checkout: help, schema, Puerto, report, optional FFmpeg export and MCP handshake. Publish only authorized candidate, download remote bytes and repeat minimal consumer checks. Verify update/rollback/uninstall without deleting projects. Keep FFmpeg external initially and document supported versions/licenses. On Bazzite use user-local bin. Evaluate dist packaging without generated GitHub Actions. Never claim unsupported platforms.

## Proposed onboarding
version --json with revision, doctor --json, capabilities --json from actual command registry, init --template puerto, demo with local output directory. These are proposals, not existing commands. Ship examples independently from source checkout.

## Backlog intake
Use official CLI from the planning authority, reconcile existing tasks and allocate native IDs. Proposed increments: consumer manual/examples; capability discovery/onboarding; packaging and clean install; skill integration and real agent pilot; SDK distribution readiness. Packaging follows onboarding; pilot follows manual/discovery; SDK follows license/API decision. One owner per task, compatible scopes, no overlapping writers. Evidence must distinguish PASS/FAIL/NOT_RUN. No automatic publication or spend.
