# Animatic playback and retiming (SAI-182)

Play a storyboard as a timed animatic without re-rendering
the shot: one validated range manifest over the board's
held stills, one labelled movie from the current encoder,
and the existing job ledger for long encodes.

## First check (Orbe board)

The eight SAI-153 events hold the film `[0, 84)` exactly
once:

| Panel | Held range | Still montage |
|---|---|---|
| 0 | `[0, 13)` | 0 |
| 1 | `[13, 19)` | 13 |
| 2 | `[19, 23)` | 19 |
| 3 | `[23, 24)` | 23 |
| 4 | `[24, 42)` | 24 |
| 5 | `[42, 60)` | 42 |
| 6 | `[60, 83)` | 60 |
| 7 | `[83, 84)` | 83 |

84 output frames at 24 fps are 3.5 seconds. The one-frame
hold at panel 3 is a real hold: output frame 23 shows that
still alone.

## Commands

```bash
# Manifest only (zero encodes, zero draws):
cargo run --release --locked -- animatic REQUEST.json
cargo run --release --locked -- animatic - < request.json

# Encode (materializes each panel once, then reuses the
# stills; existing destinations are protected):
cargo run --release --locked -- animatic REQUEST.json board.mp4

# Typed consumer example (retime + undo + encode + decode):
cargo run --release --locked --example sai182_animatic -- /tmp/board.mp4
```

The request mirrors `storyboard` (document or `orrery_plan`,
subject, seed, limit, look, expected revision) plus:

- `gap_policy`: `refuse` (default), `extend_previous` or
  `extend_next`.
- `output_rate`: exact rational `{numerator, denominator}`;
  omitted reads the film rate.
- `edges`: retime edits `[{boundary, frame}]` applied in
  order; `undo_last` undoes the last one.

## Contract

- **Manifest before encode.** `AnimaticManifest` is
  published and validated before any frame is fed. A missing
  first frame (`missing_first_frame`), a gap (`range_gap`),
  an overlap (`range_overlap`), a zero-length hold
  (`empty_hold`) or an invalid source panel
  (`invalid_source_panel`) refuses with the datum path —
  unless the named gap policy fills the gap, and every fill
  is disclosed in `fills`. Overlaps always refuse.
- **No re-render.** Encoding decodes the board's
  materialized JPEG stills once per distinct payload
  (cached by digest) and feeds held frames to the external
  ffmpeg encoder. A warm complete board costs at most eight
  source stills and zero scene renders; the report counters
  keep `scene_renders`, `still_decodes`, cache hits and
  board rasterizations (before/after) on separate axes.
- **Exact clocks.** Source and output rates are rational
  (`FrameRate`). Each output frame reads the source frame
  covering its instant, so at a fractional source rate such
  as `24000/1001` read out at `24/1`, every panel boundary
  lands within one output tick of its exact position. A
  declared world hold repeats `world` while montage ranges
  keep advancing — montage time never stops.
- **Retime with undo.** Moving an internal edge by one
  frame shifts that montage frame between neighbouring
  held stills; total duration is invariant. Undo restores
  the exact earlier ranges, digest and revision. Stale
  revisions refuse (`stale_animatic_revision`).
- **Cancellation preserves the last complete version.** The
  direct entry point retains its last completed movie; a
  cancelled attempt returns no bytes and replaces nothing.
  As a job backend (`animatic_intention` +
  `AnimaticBackend`), the manifest digest rides in the
  backend name: a changed timeline or profile under a
  reused idempotency key conflicts at submit, a cancelled
  generation publishes no artifact, and any earlier complete
  artifact still opens byte-identical.
- **Honest labelling.** The report and the movie metadata
  say `animatic`. `distinct_source_stills` and
  `held_frames` disclose every repeated image, and
  `certifies_continuous_action` / `continuous_action_verified`
  stay `false`: held stills are timing evidence, never
  continuous-action evidence. Nothing here approves a take.

## Surfaces

- Rust SDK: `saiakera::animatic` (`AnimaticSession`,
  `prepare_animatic`, `AnimaticProfile`, `animatic_intention`).
- CLI: `animatic REQUEST.json [OUTPUT.mp4]` (or `-` on stdin).
- MCP recipe `orrery-animatic`: read-only manifest only,
  bounded under the recipe result cap. No movie travels over
  MCP (`movie: "not_encoded_local_only"` in the result);
  encoding stays on the local CLI/SDK surface and that
  absence is never counted as live transport integration.

## Limits

- One bounded encode admits at most 3600 output frames.
- No audio mixing, no event selection (the board as built
  is the input), and no interpolation between stills.
- Timeline rates are exact rational parameters. The board
  rehearsal path still declares integer film fps (a
  pre-existing v1 limit), so a fractional-rate film builds
  its board at the integer declaration and carries its
  exact rate into the timeline, where the one-tick mapping
  is verified (`24000/1001` source read out at `24/1`).
- JPEG stills decode through the external ffmpeg, the same
  tool as the encoder; without it, encoding refuses
  `encoder_unavailable` and substitutes nothing.
