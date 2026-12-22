# Comic pages with anchored dialogue (SAI-188)

Lay out two comic pages over an existing storyboard
(SAI-177): the eight board panels keep their stable
identities (shot, original subject id, event, still
reference, pose digest, source revision) and are placed,
never re-selected or re-drawn. Layout is pure geometry
over those references — zero pose renders, zero still
renders.

## First check

Place the eight Orbe panels on two pages (four per page,
row-major reading order), declare speaker `sol` on the
occlusion-peak panel with a protected face region, and
lengthen one Spanish line until every bounded balloon
candidate collides with that face: the result is a
located `overflow` with the full text intact, not a
refusal.

## Commands

```bash
# Layout only (zero encodes, zero draws): one JSON line.
cargo run --release --locked -- comic REQUEST.json
cargo run --release --locked -- comic - < request.json

# Export (materializes each panel once through its review
# reference; existing destinations are protected):
cargo run --release --locked -- comic REQUEST.json pages.html
```

The request names exactly one source (`document` with
`subject`/`seed`, or an installed `orrery_plan` wire), the
board `limit`, and the comic declarations keyed by stable
event id:

```json
{
  "document": { "...": "editable rehearsal document" },
  "subject": "sol",
  "seed": 7,
  "speakers": {
    "uno:occlusion-peak": {
      "speaker": "sol",
      "anchor": [0.27, 0.72],
      "protected_face": { "x": 0.05, "y": 0.35, "w": 0.5, "h": 0.6 }
    }
  },
  "dialogue": { "uno:occlusion-peak": "No cruces aún, espera." },
  "ink": true,
  "halftone": true
}
```

(`orrery_plan` — the installed plan wire as data, never a
path — may replace `document`/`subject`/`seed`.)

`anchor` and `protected_face` are panel-relative unit
coordinates. Dialogue without a declared speaker refuses
as `unknown_speaker`; any external resource refuses as
`unsafe_external_resource` (located by opaque
`sai-comic-page/v1:` / `sai-comic-panel/v1:` references)
and is never fetched.

## Contract

- `saiakera.comic.v1` layout: two self-contained pages
  with A4 trim, bleed and safe-area geometry, crop
  transforms, explicit gutters, the reading-order list
  and the ordered transcript. Exported HTML is verified
  at print scale and at half-size preview scale
  (0.5); geometry scales linearly.
- Each balloon carries its full text intact, wrapped
  lines, glyph bounds from the declared measurer
  (`declared_estimate_v1` — an honest estimate, not font
  shaping), a speech tail anchored to the declared
  speaker in page coordinates, and every bounded
  alternative judged against the protected face, the
  safe area, the trim/bleed and earlier balloons. A
  collision with no clean candidate yields a located
  `overflow` alternative set; the text is never truncated.
- One balloon edit (`balloon_edits`, or
  `ComicSession::edit_balloon`) reflows only its page for
  a fixed layout at zero new pose/still renders; undo
  restores the prior page, text and comic revision. A
  stale comic revision refuses as `stale_comic_revision`
  and a stale source binding as `stale_source_revision` —
  nothing is silently rebound.
- Untrusted text is escaped on export. Optional local
  ink/halftone decoration is CSS-only treatment:
  `certifies_source_shot` is always false.
- MCP recipe `orrery-comic-pages` publishes the bounded
  layout read-only (zero encodes); the exported pages are
  local CLI/SDK only (`export: not_attached_local_only`)
  over that transport, never counted as live integration.
