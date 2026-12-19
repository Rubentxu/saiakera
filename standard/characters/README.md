# Standard characters (SAI-073)

Procedural stylized humans as data: five typed SAI-071 recipes
that resolve deterministically to SAI-069 geometry, SAI-070
parts and anchors, and — through the generator in
`src/procedural/humanoid.rs` — to a 16-bone SAI-085 rig with
rigid articulated wardrobe. No downloads, no external models,
no code in recipes: every file below is bounded declarative
data (parameters, shape templates, placements, anchors).

| File | Recipe id | Space | Parts |
|---|---|---|---|
| `humanoid.json` | `humanoid` | root (ground center) | 19: 16 bone parts + nose + 2 eyes |
| `wardrobe-coat.json` | `wardrobe-coat` | torso bone frame | 2: coat body (extrusion), collar |
| `wardrobe-hat.json` | `wardrobe-hat` | head bone frame | 2: brim, crown |
| `wardrobe-boots.json` | `wardrobe-boots` | foot bone frame | 2: shaft, foot (instantiated per foot) |
| `hair.json` | `hair` | head bone frame | 2: cap, back panel |

## Conventions

Right-handed, Y up. Character-local origin at the ground
center under the pelvis; the character faces +Z (nose, eyes
and toes at positive Z; hair back and coat hem toward −Z);
the character's left is at +X, right at −X. Lengths are
meters. The facing yaw supplied by the generator rotates the
root instance only; rig evaluation composes it through
`GeneratedCharacter::root_world()`.

Body parts are authored centered on their segment center.
Each bone's pivot is its proximal joint in geometry space —
the wrist for hands, the ankle for feet, the neck joint for
the head — so rotating a bone turns its geometry about that
joint. Wardrobe recipes are authored directly in their host
bone frame with translation-only placements, which is what
lets rig attachments (rigid by construction) carry them
exactly under forward kinematics.

## Parameters

Recipe parameters are absolute meters. The JSON defaults are
the reference adult at 1.75 m, default proportions. The
generator computes invocations from typed proportion
fractions of the total height (height range 0.60–2.60 m; the
eight vertical fractions must sum to 1 so the crown lands
exactly at the requested height). Rejected inputs carry
stable codes: `invalid_humanoid_parameter` for out-of-range
fields and `invalid_proportions` for joint invariants
(vertical sum, shoulders ≥ hips, head < shoulders, chest ≤
shoulders, hip spacing clears the thigh radius, fingertips
above ground). SAI-069 mesh budgets and the SAI-048 operation
charge abort resolution with their own codes.

## Two preset characters

`HumanoidSpec::harbor_worker()` and
`HumanoidSpec::cartographer()` in the generator module are
the distinguishable pair: different actors, heights
(1.78 m / 1.62 m), shoulder and head proportions, wardrobe
sets (coat + boots / hat + boots), hair back lengths
(short / long), facings (0 / +30°) and palettes. Their tests
assert different fingerprints, bounds and wardrobe part sets.

## Bounds evidence (no renderer)

`CharacterBounds` reports the character-local AABB union of
every resolved part: front evidence is the nose and toe
extents at +Z, back evidence the hair panel at −Z, side
evidence the symmetric X extents at the shoulder line. The
task's front/side/back contact sheet needs the renderer
surface (SAI-079+) and is not claimed here; neither is
skinning or photorealism — parts are rigid and overlap
slightly at the joints.

## Identity and representations

One actor id owns every part of a generated character,
whatever the representation: `generate` emits the
`articulated` instances plus the rig, `generate_proxy` the
same `(actor, part)` set labelled `proxy` without a rig.
That shared identity is the semantic-LOD groundwork; the
meshes themselves are representation-independent SAI-069
data.
