# Standard procedural catalog (SAI-074)

Reusable recipe documents in the SAI-071 recipe language —
bounded, data-only, deterministic. One `<id>.json` file per
recipe; the file stem is the catalog id. Every mesh is
generated locally by the resolver: no external asset is
downloaded or embedded.

| Folder | Recipe | Content |
|---|---|---|
| `environments/` | `station` | Platform, column row, canopy, tunnel mouth, lamp row; bench prop, sign and door frame as scale cues |
| `environments/` | `road` | Roadway slab, centre lane dashes, edge lines, sidewalks, streetlights, composed road vehicle |
| `vehicles/` | `boat` | Extruded hull with pointed bow, deck, keel, cabin and roof, mast, boom, furled sail, rudder |
| `vehicles/` | `train` | Frame, boiler and smokebox, chimney and lip, steam dome, cab and roof, cowcatcher, two wheel rows |
| `vehicles/` | `road-vehicle` | Body, cabin and roof over four named wheels with pivot anchors |
| `creatures/` | `sea-creature` | Ellipsoid body and head, eyes, hinged jaw with repeated upper/lower teeth, pectoral fins, dorsal fin, two tail segments, flukes |
| `props/` | `bench` | Seat, backrest and legs (composed by the station) |

## Conventions

- Units are explicit: lengths in meters (`Meter`), counts
  integer, scales dimensionless. Parameter ranges are
  declared in each document and re-checked at resolution.
- Coordinates: Y up, meters. Each recipe documents its
  asset-root origin and forward axis; anchors are semantic
  points in asset-root space.
- Vehicle parts and creature parts are named for later
  articulation (SAI-085/SAI-086): the creature's
  `jaw_pivot`, `fin_left_pivot`/`fin_right_pivot` and
  `tail_pivot_1`/`tail_pivot_2` anchors sit at the proximal
  joint points, each owned by the part it articulates.
- Layout offsets that need halving or negation are their
  own typed length parameters (the recipe language has no
  inter-parameter arithmetic, by design). The Rust
  `saiakera::procedural::world` `*Params` structs compute
  them from ergonomic totals and validate proportions
  between parameters (row spans, beam ratios, tooth rows).

## Loading

```rust
use saiakera::procedural::world::load_standard_catalog;
use saiakera::operation::OperationContext;

let catalog = load_standard_catalog(
    std::path::Path::new("standard"),
    &OperationContext::unlimited(),
)?;
```

The same documents embed unchanged into the cinematic
catalog `recipes` map (SAI-060/071) and load under a
`recipes/` folder kind through `FolderCatalogResolver`.
