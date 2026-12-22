# Saiakera

**Shot direction with agents and Rust** · Independent project · December 17, 2026

> Oculta la sonda al principio. A partir del segundo tres quiero ver al menos el 90 %. Deja el plano anterior tal como está.

The first part can be rehearsed today with the Puerto CLI. The
last sentence fixes the product jump. To honor it, the world must
be shared between cameras, cut continuity must be evaluated and
the approved shot must stay out of the agent's reach.

| Initial camera · 2 m | Almost valid · 5 m | Proposal · 5.50 m |
|---|---|---|
| ![The pillar blocks the probe](evidence/before.jpg) | ![Part of the probe is still blocked](evidence/near.jpg) | ![The probe clears the threshold](evidence/after.jpg) |
| 14.36 % visible at F72 | 88.79 %. Only F72 fails | 96.70 %. Complies with the whole shot |

[Replay the five-second guide](evidence/guide.mp4) · [Run the prototype](PUERTO.md) · The product proposal, decisions and the `SAI-*` board live in the workspace's private Home Repo (`saiakera-home`).

## Opening the project

This repository is the public `saiakera` product. The workspace
is formed by two sibling repositories: `saiakera` (this repo:
Rust code, examples, evidence and script) and `saiakera-home`
(private home repo with the steering and the **single backlog**
`SAI-*`). The board does not live in this repository; tasks are
operated with the CLI from `saiakera-home/`.

The verified CLI is **Backlog.md 1.57.4**. With the `backlog`
executable on PATH, these commands read the board from
`saiakera-home/`.

```bash
backlog --version
backlog doctor
backlog milestone list --plain
backlog task list --ready --sort priority --plain
backlog task view SAI-001 --plain
```

If the executable is not yet available, the one-off alternative
with Node and npm is `npx --yes backlog.md@1.57.4 task list --ready --plain`. The first use downloads the tool. To open the local web board use `backlog browser` and the address it prints. The rehearsal program works without Backlog.md.

## User documentation

Start here if you have no Rust: the
[Manual de usuario (ES)](docs/MANUAL.es.md) covers downloading the
prebuilt archive, verifying `SHA256SUMS`, installing into a user
directory, and updating, rolling back or uninstalling without
losing your projects. No GitHub Release is published yet — the
manual describes the local candidate route (the published-release
route is the same steps once a release exists) and never claims a
release that does not exist.

- [Manual de usuario (ES)](docs/MANUAL.es.md)
- [Quickstart (prebuilt archive)](docs/QUICKSTART.md)
- [Distribution and release candidate](docs/DISTRIBUTION.md)
- [Release pipeline (PipelineK, local only)](docs/RELEASE-PIPELINE.md)

## What to try first

With Rust and Cargo, from the root and with the default build
directory, run the following.

```bash
cargo test --release --locked
cargo run --release --locked -- plan examples/puerto.json
cargo run --release --locked -- lab examples/puerto.json rehearsal.html
```

This repo's verification levels (development, task, CPU
integration with Puerto/F72 regression and multimedia) run with
`./scripts/gates.sh g0|g1|g2|g3|all`; each records duration and
whether it compiled cold or warm. Detail and real measurements
in [docs/gates.md](docs/gates.md).

A typed TypeScript SDK for the installed binary lives in
[`sdk/typescript/`](sdk/typescript/README.md): discovery,
clock-range reads and modules measurement in one domain call
each, types generated from the published schemas, verified by
`./scripts/gates.sh lane sdk`.

Open the generated local report in a browser with JavaScript.
It needs no AI account. The last order protects existing files.
Use another name if a report already exists. To review the
500 cm case use `check examples/puerto.json examples/near.json`.
Exit 2 is the expected failure. To request only the first
failure, with its reason and the image reference, use
`cargo run --release --locked -- diagnose examples/puerto.json examples/near.json`: the answer is one JSON line and does not
bring the report's 120 samples.

The two-take Director sheet (`lab --director --compare`) lets
one keyboard selection name the same review frame in both
candidates, with native verdicts and explicit not-measured
sides, and registers bounded WebMCP inspect/select tools
only when the browser really offers them (SAI-160). Detail
in [docs/director-alternatives.md](docs/director-alternatives.md).

## Reading the proposal on the board

The single board and its native documents live in the private
Home Repo (`saiakera-home/backlog/`). From `saiakera-home/`:

| Question | Native document |
|---|---|
| What to build and what to delegate to libraries? | `doc-001` — De una nota de dirección a una toma verificable |
| Which film serves as the test? | `doc-002` — El paso. Guion técnico y prueba de continuidad |
| How to separate assignments and when to check integration? | `doc-003` — Delegar un cambio sin perder la autoridad del tablero |
| What is verified and with what limits? | `doc-004` — Evidencia de Puerto y límites de la propuesta |

Documents are consulted with `backlog doc view doc-001 --plain`. Proposed decisions are in `backlog decision list --plain`. Conditioned research lines are consulted with `backlog draft list --plain`. Current state is always read from the board.

**It would enter through SAI-001.** The minimum delivery is being
able to inspect both sides of a cut without restarting the
action. SAI-002 allows correcting the viewer independently if
the reserved files do not overlap. The first tasks can be worked
without external service nor GPU.

## Prompt to start with a local agent

> Work in the Saiakera workspace. Planning authority is the
> single backlog of `saiakera-home/` (tasks `SAI-*`, tagged
> `repo:saiakera`); the product is in `saiakera/`. Use
> backlog-agile-workflow and delegated-task-loop if available.
> Consult the project instructions, the current board and
> SAI-001. If still available and reservable, implement only
> that increment and check the continuity of F59 and F60 without
> breaking Puerto v1. Record the result through the Backlog.md
> CLI. Preserve others' work, do not publish and do not use paid
> services. If evidence is missing, state precisely what remains
> pending.

## What this edition contains

The current executable rehearses a single fixed-geometry shot
on CPU. The new case [El paso](fixtures/paso/guion.json) is a
design reference to test times, assembly and narrative. It is
not yet an executable input nor a generated film. Support for
multiple shots, GPU, GLB, MCP and external generation is
proposed on the board. New tasks start open. A proposed decision
is not presumed approved.

This repository contains no credentials, compiled tools nor
instructions to start services automatically. Remote operations
and automatic board commits are disabled in the home
configuration.

## License

Licensed under MIT OR Apache-2.0, at your option. See
[LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).

## Learn with Action Cinema

[Beginner course: nine editable cinematic exercises, certified end-to-end in a clean export](docs/examples/action-cinema/README.md).
