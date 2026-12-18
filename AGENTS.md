# Working in Saiakera

This repository is the public Rust product `saiakera`. **It has
no backlog of its own**: planning authority is the single board
of the sibling private Home Repo, `../saiakera-home/backlog/`
(tasks `SAI-*`, tagged `repo:saiakera`).

Before working here:

1. Read `../saiakera-home/AGENTS.md` (authority, session start
   and collaboration rules) and reconcile with
   `../saiakera-home/repos.md`.
2. Read the current Backlog.md instructions from
   `../saiakera-home/` (`backlog instructions overview`) and run
   `backlog task view <ID> --json` before modifying the product.
   Tasks are maintained through the official CLI or MCP from the
   home; do not create a parallel board or edit backlog Markdown
   in this repository.
3. Coordination and delegation follow `backlog-agile-workflow`
   and `delegated-task-loop`: one assignment per task with
   minimal context, scope, review, budget, real reservation and
   verifiable evidence (guide `doc-003` of the home board). A
   pending process keeps its ownership until reconciled.
4. No `push` or remote operations without an explicit user
   instruction in the session. With parallel agents on this
   product, each one uses an independent `git worktree`.

Current code lives in `src/`. `examples/` and `evidence/`
contain reference inputs and results for the Puerto shot. The
script in `fixtures/paso/` is editorial test material. Proposed
decisions (`decision-001`..`decision-005` in the home) do not
describe already-installed capabilities.

The Puerto test completes with `cargo test --release --locked`.
Fit verification to the change and demonstrate the criteria from
the corresponding usage interface. Do not automatically replace
prior evidence if a regression alters a count. If the sources
participating in the revision change, re-check the patch
examples against the new binary.

This repository grants no authorization to publish, send media
to third parties or spend credits. When a task involves those
operations, use local simulations unless expressly authorized
for the real destination. Always record what ran and what could
not be verified.
