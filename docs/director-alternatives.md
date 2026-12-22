# Director shot alternatives and optional WebMCP actions (SAI-160)

The two-take Director sheet compares the same two takes for a
human reader and for a browser agent, without screenshots and
without a second authoring model. It stays a single offline
HTML file: no server, no desktop application, no external
request.

```bash
cargo build --release --locked
./target/release/saiakera lab --director --compare \
    docs/examples/action-cinema/harbor/film.json \
    docs/examples/action-cinema/harbor/film-repaired.json \
    director-compare.html
```

Open `director-compare.html` in any browser with JavaScript.
The interactive rehearsal in the same template (single take,
`lab --compare`) is unchanged.

## The alternatives index

The payload of a two-take sheet carries an additive
`saiakera.director-alternatives.v1` index next to
`director_compare` (see `lab::AlternativesIndex`):

- `candidates` — exactly two entries, `before` and `after`,
  each with its film revision, native legacy verdict
  (`legacy_passed`, `legacy_failed_frames`, `first_failure`)
  and measurement coverage (frames measured of total, contact
  sheet included of candidates with its truncation flag, and
  the unknown/measured subject lists), copied verbatim from
  the candidate's Director report.
- `frames` — the ascending union of montage frames the report
  retained, from each candidate's contact sheet first and
  then its comparison samples. Each side carries shot,
  local/world frame, source (`contact_sheet` or
  `compare_sample`), kind, failure reason when it breaches,
  measured visibility (`visible_pct`, `visible_px`,
  `isolated_px`) and the revision-bound still reference
  (`sai-review-still/v1:<montage>:<revision>`, the same handle
  `review::still_handle` mints). An absent side means this
  report retained no measure at that frame for that
  candidate: its final visibility there has not been measured
  and is never shown as zero. The index carries no image
  bytes; stills stay in the contact sheet or the
  `lab --compare` sheet.
- `events` (optional) — when the sheet is written with a
  SAI-153 review report
  (`lab::write_director_compare_with_review_ctx`), the
  selected events travel verbatim: event id, shot, subject,
  montage/local/world frames, reason, evidence reference
  (`sai-review-evidence/v1:<event>:<revision>`), matched
  still reference and pose digest, plus `omitted_events`,
  `review_revision` and the exact `review_coverage` claim
  (named frames only; `covers_all_frames` stays false).
  References are never re-minted or repaired: one bound to a
  moved-on revision travels stale and is denied at inspection.
  Film candidate revisions and the review revision are
  separate namespaces; each reference is judged only against
  its own. When no review is supplied the fields are omitted
  from the payload entirely.

## Keyboard operation (offline, no WebMCP needed)

The selector at the top of the Director compare view is a
group of native buttons, one per retained montage frame
(`F102` …), plus one per review event when events are
present. Tab reaches the group; ArrowRight/ArrowLeft move
the selection and focus together, Home/End jump to the ends,
Enter/Space activate. The selected frame answers in both
candidates at once in an `aria-live` detail region: measured
visibility per side (or the explicit not-measured line),
each candidate's native verdict and coverage line, and, for
an event, its shot, montage/local/world frames, reason,
evidence reference and the missing-coverage line. All labels
from the payload are written as text, never as markup.

The same two functions are exposed read-only for browser
tooling as `window.SaiakeraAlternatives`
(`selectReviewFrame(montage)`, `inspectReference(reference)`,
`selectedMontage()`). They draw nothing, fetch nothing and
publish nothing.

## Optional WebMCP actions

When the browser exposes a real WebMCP surface
(`navigator.modelContext` with `registerTool`, or
`provideContext`), the page registers exactly two tools
against the loaded report and nothing else:

| Tool | Input | Returns |
|---|---|---|
| `saiakera_inspect_alternative` | `{reference}` — a still or evidence reference from the loaded index | The same detail as keyboard selection (`kind`, `reference`, candidate role, shot, montage/local/world, reason, event, per-candidate verdict/coverage/measured visibility), or `{error:{code,message}}` with `stale_review_reference`, `foreign_review_reference` or `unknown_frame` |
| `saiakera_select_review_frame` | `{montage_frame}` — a retained montage frame | Selects that frame in both candidates exactly as the keyboard does and returns the same detail |

There is no render, materialize, filesystem or publication
tool: an expired panel reference can only be denied as
stale. Both input schemas are closed
(`additionalProperties: false`).

Degradation is the default path, not an error case:

- No `navigator.modelContext`, no registration method, or a
  denied registration: a status line says WebMCP is
  unavailable/denied and the keyboard comparison keeps
  working offline, with no external request.
- No alternatives index in the payload (single-take sheet,
  older sheets): no selector, no registration attempt, and
  the existing local Director review renders exactly as
  before.

## Verification

```bash
export CARGO_TARGET_DIR="$PWD/target"
cargo test --release --locked --test sai160_director_alternatives
python3 tests/sai160_browser_check.py director-compare.html
./scripts/gates.sh g1 sai160
```

The Rust test checks index data parity (IDs, verdicts,
coverage, verbatim events, one-sided frames) and the
template contract (bounded adapter, no fetch/eval/render
route, degradation without an index). The Python check runs
a real headless Chromium (Playwright) through the keyboard
path, the no-WebMCP path, stale/foreign references,
untrusted labels and an injected *simulated* provider.

Honest limit: a simulated provider proves only the adapter
code path. Real browser WebMCP support stays **NOT_RUN**
until a Chromium with a genuine `navigator.modelContext`
provider executes the tools; the check prints
`REAL-WEBMCP NOT_RUN` and never upgrades a mock to support.
