# Distribution proposal (not implemented)

Use distribution-first-release and PipelineK local CI. Do not introduce a parallel GitHub Actions workflow.

## License

MIT OR Apache-2.0 (owner decision, SAI-051). Canonical texts are in `LICENSE-MIT` and `LICENSE-APACHE` at the repository root, and `Cargo.toml` declares `license = "MIT OR Apache-2.0"`. No `NOTICE` file: Apache-2.0 §4(d) requires reproducing a NOTICE only when redistributing a work that includes one from its licensor; this is original work with none to reproduce. Add a `NOTICE` if NOTICE-bearing third-party components are ever bundled. Dependencies keep their own licenses; the SBOM records them per release.

## Portfolio
- CLI: GitHub Releases archives for Linux x86_64 first; Linux arm64, macOS and Windows only after native smoke tests. Build locked with MCP feature. Include binary, license/NOTICE, quickstart, schema and small self-contained examples. No private backlog, secrets or internal evidence.
- Rust SDK: pinned Git dependency initially; crates.io after API and package metadata are ready and publish=false deliberately changed (license settled by SAI-051; the publish flip is SAI-057). Test external consumer.
- Skill: independently installable saiakera-authoring in agent-skills; no bundled binary.
- OCI, Homebrew, WinGet and Nix later when demand justifies maintenance.

## Candidate and release
Resolve revision/version, build once per target, package allowlist, SHA256SUMS, SBOM, build provenance, signature if signing infrastructure exists. Verify extracted bytes without Rust or checkout: help, schema, Puerto, report, optional FFmpeg export and MCP handshake. Publish only authorized candidate, download remote bytes and repeat minimal consumer checks. Verify update/rollback/uninstall without deleting projects. Keep FFmpeg external initially and document supported versions/licenses. On Bazzite use user-local bin. Evaluate dist packaging without generated GitHub Actions. Never claim unsupported platforms.

## Proposed onboarding
version --json with revision, doctor --json, capabilities --json from actual command registry, init --template puerto, demo with local output directory. These are proposals, not existing commands. Ship examples independently from source checkout.

## Backlog intake
Use official CLI from the planning authority, reconcile existing tasks and allocate native IDs. Proposed increments: consumer manual/examples; capability discovery/onboarding; packaging and clean install; skill integration and real agent pilot; SDK distribution readiness. Packaging follows onboarding; pilot follows manual/discovery; SDK follows the publish decision (SAI-057; license settled by SAI-051). One owner per task, compatible scopes, no overlapping writers. Evidence must distinguish PASS/FAIL/NOT_RUN. No automatic publication or spend.
