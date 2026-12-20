//! Resolved-transform consumption, actor masks and the
//! skinning gate (SAI-091).
//!
//! Both renderers of this spike — the CPU core oracle side
//! (the software proxy rasterizer below, mirroring the
//! `measure_group`/`View::sample` counting semantics) and the
//! Bevy GPU adapter (`procedural.rs`) — consume **identical
//! resolved transforms**: per-part world affines that were
//! already resolved by the product core.
//!
//! The resolution sources are data, never stepping:
//!
//! - SAI-085 forward kinematics output ([`RigWorld`]) for a
//!   pose the caller evaluated, including rigid attachments
//!   (AC2 first half: attachments bake verbatim, no skinning).
//! - SAI-089 replay output ([`ResolvedFrame`], from
//!   `MotionTrack::sample_exact` / `sample_mapped`): stored
//!   body states read back purely, as the bake module's
//!   type signatures guarantee.
//! - SAI-070 resolved instances ([`Resolved`]) at an explicit
//!   frame, the path the Puerto smoke already uses.
//!
//! Nothing in this module calls `Rig::evaluate`, a clip
//! sampler or a physics step: the conversion functions take
//! the resolved values by reference and copy the affines out
//! ([`AffineSpec`] is `Copy`), so a converted [`PartSpec`] is
//! a snapshot the backend cannot move. Re-evaluating FK with
//! another pose afterwards cannot change converted parts
//! (the no-stepping test pins this by construction).
//!
//! Actor masks aggregate parts (AC3): every part carries its
//! semantic `(actor, part)` identity (SAI-070); collapsing a
//! part-ID buffer to per-actor IDs reproduces the union
//! semantics of `transforms::measure_group` (isolated =
//! union once, visible = frontmost part of the actor) and of
//! the lab `actor_mask_rgb` classification (`View::sample`,
//! read as project evidence, not called: it is Puerto-view
//! specific and private). Mask agreement between the CPU
//! proxy and the GPU buffer is a metric of its own, reported
//! separately from any RGB statistics.
//!
//! Optional Bevy skinning (AC2 second half) is gated, never
//! assumed: [`check_skin_compatibility`] compares a
//! GLB-style skin (joint names in order, inverse bind
//! matrices) against core rig identity (bone ids in
//! declaration order, rest-pose FK worlds). Count, name,
//! order, finiteness, invertibility and bind-pose checks
//! each reject with a stable kind; there is no fallback to
//! rigid rendering or to a guessed joint order. The
//! reference linear-blend-skinning computation
//! ([`skin_vertices`]) is the CPU mirror of the GPU vertex
//! shader math, so a compatible skin can be verified at
//! bind pose (identity) and at a posed instant.

use std::collections::BTreeMap;

use saiakera::geometry::{Budget, Mesh as CoreMesh, Radian};
use saiakera::modules::{Assembly, Instance, Resolved, ResolvedCamera};
use saiakera::motion::bake::ResolvedFrame;
use saiakera::motion::clip::{ClipDef, Keyframe, LoopMode, RootMotionPolicy};
use saiakera::motion::rig::{
    Bone, BoneId, Joint, JointId, JointKind, JointValue, Pose, Rig, RigWorld,
};
use saiakera::scene::Meter;

use crate::contract::{AdapterError, AdapterItem, AffineSpec, BakedMesh, bake, validate_items};
use crate::{H, W};

/// Bind-pose world translation tolerance, in meters: the
/// GLB bind world of a joint must sit within this distance
/// of the core rest-pose FK world of the same bone. Float
/// round-trip through glTF accessors is far tighter; this
/// bound admits serialization noise and nothing structural.
pub const BIND_TRANSLATION_TOLERANCE_M: f32 = 1.0e-4;
/// Bind-pose linear-part tolerance (max absolute element
/// difference between the GLB bind rotation and the core
/// rest rotation).
pub const BIND_LINEAR_TOLERANCE: f32 = 1.0e-4;

/// Rejection while building a resolved scene from already
/// resolved core output. `kind` is the stable machine string
/// used in JSON rows and test assertions.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolveError {
    /// Stable rejection kind.
    pub kind: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

impl ResolveError {
    fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
    /// One JSON limitation row (the spike's row shape).
    pub fn to_json_row(&self) -> String {
        let escaped = self
            .detail
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', " ");
        format!(
            "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
            self.kind, escaped
        )
    }
}

/// Column-major 4x4 matrix in plain arrays, the glTF
/// convention (`m[col][row]`, vectors multiply on the right:
/// `p' = M * p`). Plain arrays cross the glam-version seam
/// exactly like [`AffineSpec`]; the Bevy side converts to its
/// own `Mat4` at upload.
pub type Mat4Spec = [[f32; 4]; 4];

/// The 4x4 identity in the `Mat4Spec` layout. Part of the
/// contract surface for integrators; exercised by tests.
#[allow(dead_code)]
pub const MAT4_IDENTITY: Mat4Spec = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Embeds an affine (row-major linear plus translation) as a
/// column-major 4x4 with bottom row `(0, 0, 0, 1)`.
pub fn mat4_from_affine(affine: &AffineSpec) -> Mat4Spec {
    let l = &affine.linear;
    [
        [l[0][0], l[1][0], l[2][0], 0.0],
        [l[0][1], l[1][1], l[2][1], 0.0],
        [l[0][2], l[1][2], l[2][2], 0.0],
        [
            affine.translation[0],
            affine.translation[1],
            affine.translation[2],
            1.0,
        ],
    ]
}

/// Extracts the linear rows of a column-major 4x4:
/// `rows[row][col] = m[col][row]`.
pub fn mat4_linear_rows(m: &Mat4Spec) -> [[f32; 3]; 3] {
    [
        [m[0][0], m[1][0], m[2][0]],
        [m[0][1], m[1][1], m[2][1]],
        [m[0][2], m[1][2], m[2][2]],
    ]
}

/// Translation column (image of the origin), if finite.
pub fn mat4_translation(m: &Mat4Spec) -> [f32; 3] {
    [m[3][0], m[3][1], m[3][2]]
}

/// Applies a column-major 4x4 to a point (affine, `w = 1`).
pub fn mat4_apply_point(m: &Mat4Spec, p: [f32; 3]) -> [f32; 3] {
    let v = [p[0], p[1], p[2], 1.0];
    let mut out = [0.0_f32; 3];
    for row in 0..3 {
        out[row] = m[0][row] * v[0] + m[1][row] * v[1] + m[2][row] * v[2] + m[3][row] * v[3];
    }
    out
}

/// Matrix product `a * b` in column-major layout (apply `b`
/// first, then `a`).
pub fn mat4_mul(a: &Mat4Spec, b: &Mat4Spec) -> Mat4Spec {
    let mut out = [[0.0_f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = a[0][row] * b[col][0]
                + a[1][row] * b[col][1]
                + a[2][row] * b[col][2]
                + a[3][row] * b[col][3];
        }
    }
    out
}

/// Inverse of a rigid affine (orthonormal linear part):
/// `[R^T | -R^T t]`. `None` when the linear part is not
/// finite or not orthonormal within 1e-4 (a non-rigid input
/// must not silently produce a wrong inverse here; the
/// general matrix inverse below is the gate's tool).
pub fn inverse_rigid_affine(affine: &AffineSpec) -> Option<AffineSpec> {
    if !affine.is_finite() {
        return None;
    }
    let l = &affine.linear;
    // Orthonormality: columns unit and pairwise orthogonal.
    for c1 in 0..3 {
        let n1 = l[0][c1] * l[0][c1] + l[1][c1] * l[1][c1] + l[2][c1] * l[2][c1];
        if (n1 - 1.0).abs() > 1.0e-4 {
            return None;
        }
        for c2 in (c1 + 1)..3 {
            let d = l[0][c1] * l[0][c2] + l[1][c1] * l[1][c2] + l[2][c1] * l[2][c2];
            if d.abs() > 1.0e-4 {
                return None;
            }
        }
    }
    let transpose = [
        [l[0][0], l[1][0], l[2][0]],
        [l[0][1], l[1][1], l[2][1]],
        [l[0][2], l[1][2], l[2][2]],
    ];
    let t = affine.translation;
    let inv_t = [
        -(transpose[0][0] * t[0] + transpose[0][1] * t[1] + transpose[0][2] * t[2]),
        -(transpose[1][0] * t[0] + transpose[1][1] * t[1] + transpose[1][2] * t[2]),
        -(transpose[2][0] * t[0] + transpose[2][1] * t[1] + transpose[2][2] * t[2]),
    ];
    Some(AffineSpec {
        linear: transpose,
        translation: inv_t,
    })
}

/// General 4x4 inverse (Gauss-Jordan with partial pivoting).
/// `None` when any entry is non-finite or a pivot collapses
/// (singular input). Bounded fixed-size work.
pub fn mat4_inverse(m: &Mat4Spec) -> Option<Mat4Spec> {
    // Work in row-major augmented form [m | I], 4 rows of 8.
    let mut aug = [[0.0_f32; 8]; 4];
    for row in 0..4 {
        for col in 0..4 {
            let v = m[col][row];
            if !v.is_finite() {
                return None;
            }
            aug[row][col] = v;
        }
        aug[row][4 + row] = 1.0;
    }
    for col in 0..4 {
        // Partial pivot: largest absolute entry at or below.
        let mut pivot = col;
        let mut best = aug[col][col].abs();
        for (row, values) in aug.iter().enumerate().skip(col + 1) {
            let v = values[col].abs();
            if v > best {
                best = v;
                pivot = row;
            }
        }
        if best.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !best.is_finite() {
            return None;
        }
        if pivot != col {
            aug.swap(col, pivot);
        }
        let d = aug[col][col];
        for value in &mut aug[col] {
            *value /= d;
        }
        let pivot_row = aug[col];
        for (row, values) in aug.iter_mut().enumerate() {
            if row == col {
                continue;
            }
            let factor = values[col];
            if factor != 0.0 {
                for (value, pivot_value) in values.iter_mut().zip(pivot_row.iter()) {
                    *value -= pivot_value * factor;
                }
            }
        }
    }
    let mut out = [[0.0_f32; 4]; 4];
    for row in 0..4 {
        for col in 0..4 {
            out[col][row] = aug[row][4 + col];
        }
    }
    Some(out)
}

/// One renderable part with its resolved placement already
/// applied as data: mesh, world affine (copied out of the
/// resolver output at conversion time) and semantic
/// `(actor, part)` identity (SAI-070). `render_id` is the
/// unique u24 integer-mask identity of the part (1-based;
/// 0 stays background). Actor masks aggregate these parts
/// by `actor`; the part ID pass never merges them.
#[derive(Clone, Debug)]
pub struct PartSpec {
    /// Unique integer-mask identity of this part.
    pub render_id: u32,
    /// Semantic actor (SAI-070 `actor` identity).
    pub actor: String,
    /// Part name within the actor (bone/attachment/body id
    /// by default when the core declares no part name).
    pub part: String,
    /// Provenance of the resolved placement, e.g. `bone`,
    /// `attachment`, `track_body`, `resolved_instance`.
    pub source_kind: &'static str,
    /// Provenance identifier (bone id, attachment id, body
    /// id or instance id).
    pub source_id: String,
    /// Host instance whose mesh this part renders.
    pub instance: String,
    /// SAI-069 generated mesh (positions/normals, meters).
    pub mesh: CoreMesh,
    /// Resolved world affine, copied at conversion time.
    pub world: AffineSpec,
    /// Untextured base color, sRGB 0.0..=1.0 with alpha.
    pub base_color_srgb: [f32; 4],
    /// Transparent parts are rejected by the contract.
    pub transparent: bool,
}

impl PartSpec {
    /// The contract item this part becomes for the Bevy
    /// adapter; the name reads `actor/part` for reports.
    pub fn to_adapter_item(&self) -> AdapterItem {
        AdapterItem {
            actor_id: self.render_id,
            name: format!("{}/{}", self.actor, self.part),
            mesh: self.mesh.clone(),
            world: self.world,
            base_color_srgb: self.base_color_srgb,
            transparent: self.transparent,
        }
    }
}

/// Semantic identity of one motion-track body: which actor
/// and part it belongs to and which instance mesh renders
/// it. Built from a rig by [`identity_from_rig`] (directed
/// tracks) or declared by the caller (loose bodies).
#[derive(Clone, Debug, PartialEq)]
pub struct BodyIdentity {
    /// Semantic actor of the body.
    pub actor: String,
    /// Part name within the actor.
    pub part: String,
    /// Instance whose mesh renders the body.
    pub instance: String,
}

/// Identity of every directed-track body of `rig`, in
/// declaration order (bones, then attachments — the SAI-089
/// stored body order). With `scene`, the host instance's
/// effective `(actor, part)` wins exactly as
/// `Rig::evaluate_on` refines it; without a scene, the
/// bone's declared identity or its host instance id is
/// used (the SAI-070 default). An attachment belongs to its
/// bone's actor under the attachment id as part name.
pub fn identity_from_rig(rig: &Rig, scene: Option<&Assembly>) -> BTreeMap<String, BodyIdentity> {
    let host_of =
        |instance: &str| scene.and_then(|s| s.instances.iter().find(|i| i.id == instance));
    let mut map: BTreeMap<String, BodyIdentity> = BTreeMap::new();
    let mut bone_actor: BTreeMap<&str, String> = BTreeMap::new();
    for bone in &rig.bones {
        let host = host_of(&bone.instance);
        let actor = match host {
            Some(h) => saiakera::modules::transforms::effective_actor(&h.id, h.actor.as_deref()),
            None => bone.actor.clone().unwrap_or_else(|| bone.instance.clone()),
        };
        let part = match host {
            Some(h) => h
                .part
                .clone()
                .unwrap_or_else(|| bone.id.as_str().to_string()),
            None => bone
                .part
                .clone()
                .unwrap_or_else(|| bone.id.as_str().to_string()),
        };
        bone_actor.insert(bone.id.as_str(), actor.clone());
        map.insert(
            bone.id.as_str().to_string(),
            BodyIdentity {
                actor,
                part,
                instance: bone.instance.clone(),
            },
        );
    }
    for attachment in &rig.attachments {
        let actor = bone_actor
            .get(attachment.bone.as_str())
            .cloned()
            .unwrap_or_else(|| attachment.bone.as_str().to_string());
        map.insert(
            attachment.id.as_str().to_string(),
            BodyIdentity {
                actor,
                part: attachment.id.as_str().to_string(),
                instance: attachment.instance.clone(),
            },
        );
    }
    map
}

/// A whole resolved scene: parts in render-id assignment
/// order (1-based, declaration order of the source). The
/// conversion constructors below are the only resolution
/// boundary: they read core output and copy affines; the
/// renderers downstream read this scene and step nothing.
#[derive(Clone, Debug)]
pub struct ResolvedScene {
    /// Parts in assignment order (`render_id` = index + 1
    /// for scenes built by the converters).
    pub parts: Vec<PartSpec>,
}

fn mesh_for(
    meshes: &BTreeMap<String, CoreMesh>,
    instance: &str,
    context: &str,
) -> Result<CoreMesh, ResolveError> {
    meshes.get(instance).cloned().ok_or_else(|| {
        ResolveError::new(
            "missing_mesh",
            format!("no mesh was supplied for instance {instance} ({context})"),
        )
    })
}

fn color_for(colors: &BTreeMap<String, [f32; 4]>, instance: &str, fallback: [f32; 4]) -> [f32; 4] {
    colors.get(instance).copied().unwrap_or(fallback)
}

impl ResolvedScene {
    /// Wraps already-built parts (render ids and identities
    /// are the caller's; [`ResolvedScene::validate`] still
    /// applies every contract rule).
    pub fn new(parts: Vec<PartSpec>) -> Self {
        Self { parts }
    }

    /// SAI-085 FK output as data (AC2 rigid path): every
    /// bone and every rigid attachment becomes one part
    /// whose world affine is the FK world's affine copied
    /// verbatim ([`AffineSpec::from_core`]). No pose is
    /// evaluated here — `world` is the finished resolution.
    /// An attachment part inherits its bone's actor.
    pub fn from_fk(
        world: &RigWorld,
        meshes: &BTreeMap<String, CoreMesh>,
        colors: &BTreeMap<String, [f32; 4]>,
        fallback_color: [f32; 4],
    ) -> Result<Self, ResolveError> {
        let mut parts: Vec<PartSpec> = Vec::new();
        let mut next_id: u32 = 1;
        let mut bone_actor: BTreeMap<&str, &str> = BTreeMap::new();
        for bone in &world.bones {
            bone_actor.insert(bone.bone.as_str(), bone.actor.as_str());
            parts.push(PartSpec {
                render_id: next_id,
                actor: bone.actor.clone(),
                part: bone
                    .part
                    .clone()
                    .unwrap_or_else(|| bone.bone.as_str().to_string()),
                source_kind: "bone",
                source_id: bone.bone.as_str().to_string(),
                instance: bone.instance.clone(),
                mesh: mesh_for(meshes, &bone.instance, "fk bone")?,
                world: AffineSpec::from_core(&bone.world),
                base_color_srgb: color_for(colors, &bone.instance, fallback_color),
                transparent: false,
            });
            next_id += 1;
        }
        for attachment in &world.attachments {
            let actor = bone_actor.get(attachment.bone.as_str()).map_or_else(
                || attachment.bone.as_str().to_string(),
                |s| (*s).to_string(),
            );
            parts.push(PartSpec {
                render_id: next_id,
                actor,
                part: attachment.attachment.as_str().to_string(),
                source_kind: "attachment",
                source_id: attachment.attachment.as_str().to_string(),
                instance: attachment.instance.clone(),
                mesh: mesh_for(meshes, &attachment.instance, "fk attachment")?,
                world: AffineSpec::from_core(&attachment.world),
                base_color_srgb: color_for(colors, &attachment.instance, fallback_color),
                transparent: false,
            });
            next_id += 1;
        }
        Ok(Self::new(parts))
    }

    /// SAI-089 replay output as data: one part per body of
    /// the frame, placed by `ResolvedFrame::affine_of`
    /// (identity scale; the stored rotation/translation
    /// verbatim). Pure reading — no world is stepped and no
    /// clip is evaluated. A body without declared identity
    /// or mesh, or a frame body the identity map does not
    /// know, rejects explicitly (`unknown_body`); nothing is
    /// silently dropped or defaulted.
    pub fn from_track_frame(
        frame: &ResolvedFrame,
        identity: &BTreeMap<String, BodyIdentity>,
        meshes: &BTreeMap<String, CoreMesh>,
        colors: &BTreeMap<String, [f32; 4]>,
        fallback_color: [f32; 4],
    ) -> Result<Self, ResolveError> {
        let mut parts: Vec<PartSpec> = Vec::new();
        for (next_id, body) in (1_u32..).zip(frame.bodies.iter()) {
            let body_id = body.body.as_str();
            let who = identity.get(body_id).ok_or_else(|| {
                ResolveError::new(
                    "unknown_body",
                    format!("track body {body_id} has no declared identity; refusing to guess its actor, part or mesh"),
                )
            })?;
            let affine = frame.affine_of(body_id).ok_or_else(|| {
                ResolveError::new(
                    "unknown_body",
                    format!("track body {body_id} carries no readable placement"),
                )
            })?;
            parts.push(PartSpec {
                render_id: next_id,
                actor: who.actor.clone(),
                part: who.part.clone(),
                source_kind: "track_body",
                source_id: body_id.to_string(),
                instance: who.instance.clone(),
                mesh: mesh_for(meshes, &who.instance, "track body")?,
                world: AffineSpec::from_core(&affine),
                base_color_srgb: color_for(colors, &who.instance, fallback_color),
                transparent: false,
            });
        }
        Ok(Self::new(parts))
    }

    /// SAI-070 output as data (`resolve_at` at an explicit
    /// frame): one part per resolved instance, identities
    /// from the resolver itself. This is the conversion the
    /// Puerto smoke path performs inline; named here so all
    /// three resolution sources share one boundary.
    pub fn from_core_resolved(
        resolved: &[Resolved],
        meshes: &BTreeMap<String, CoreMesh>,
        colors: &BTreeMap<String, [f32; 4]>,
        fallback_color: [f32; 4],
    ) -> Result<Self, ResolveError> {
        let mut parts: Vec<PartSpec> = Vec::new();
        for (next_id, r) in (1_u32..).zip(resolved.iter()) {
            parts.push(PartSpec {
                render_id: next_id,
                actor: r.actor.clone(),
                part: r.part.clone().unwrap_or_else(|| r.id.clone()),
                source_kind: "resolved_instance",
                source_id: r.id.clone(),
                instance: r.id.clone(),
                mesh: mesh_for(meshes, &r.id, "resolved instance")?,
                world: AffineSpec::from_core(&r.world_affine()),
                base_color_srgb: color_for(colors, &r.id, fallback_color),
                transparent: false,
            });
        }
        Ok(Self::new(parts))
    }

    /// Appends hand-placed parts (typically fixed set
    /// dressing resolved by the caller), renumbering
    /// nothing: their render ids must be fresh. Contract
    /// validation ([`ResolvedScene::validate`]) is the gate.
    pub fn extend_with(&mut self, extra: Vec<PartSpec>) {
        self.parts.extend(extra);
    }

    /// The Bevy adapter items of this scene, in part order.
    pub fn to_adapter_items(&self) -> Vec<AdapterItem> {
        self.parts.iter().map(PartSpec::to_adapter_item).collect()
    }

    /// Every contract rule over the whole scene (identity,
    /// transparency, color, transform, mesh, budget),
    /// preceded by the semantic-identity rules the contract
    /// cannot see: actor and part names must be non-empty.
    pub fn validate(&self) -> Result<(), ResolveError> {
        for part in &self.parts {
            if part.actor.is_empty() || part.part.is_empty() {
                return Err(ResolveError::new(
                    "empty_identity",
                    format!(
                        "part {} (render id {}) declares an empty actor or part name",
                        part.source_id, part.render_id
                    ),
                ));
            }
        }
        validate_items(&self.to_adapter_items()).map_err(|e: AdapterError| ResolveError {
            kind: e.kind(),
            detail: e.detail(),
        })
    }
}

/// Camera basis for the CPU proxy rasterizer, taken from
/// the core's own [`ResolvedCamera`] so the proxy and the
/// oracle raycaster share one camera definition (eye,
/// forward/right/up basis and the `k` tangent). Projection
/// below is the algebraic inverse of `ResolvedCamera::ray`
/// (pixel centers), which is what makes CPU-proxy vs
/// core-measure count comparisons meaningful.
#[derive(Clone, Copy, Debug)]
pub struct CpuCamera {
    /// Camera position, meters.
    pub eye: [f32; 3],
    /// Forward axis (unit).
    pub forward: [f32; 3],
    /// Right axis (unit).
    pub right: [f32; 3],
    /// Up axis (unit).
    pub up: [f32; 3],
    /// Tangent of half the vertical field of view.
    pub k: f32,
}

impl CpuCamera {
    /// Basis from a core resolved camera (glam vectors are
    /// read as arrays at this seam, like every core value).
    pub fn from_resolved(camera: &ResolvedCamera) -> Self {
        Self {
            eye: camera.eye.to_array(),
            forward: camera.forward.to_array(),
            right: camera.right.to_array(),
            up: camera.up.to_array(),
            k: camera.k,
        }
    }

    /// Projects a world point to continuous pixel
    /// coordinates (pixel centers at integer + 0.5 offset
    /// convention of `ResolvedCamera::ray`), with the view
    /// depth (forward distance, meters). `None` at or
    /// behind the eye plane.
    pub fn project(&self, point: [f32; 3]) -> Option<([f32; 2], f32)> {
        let v = [
            point[0] - self.eye[0],
            point[1] - self.eye[1],
            point[2] - self.eye[2],
        ];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let z = dot(v, self.forward);
        if z.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !z.is_finite() {
            return None;
        }
        let aspect = W as f32 / H as f32;
        let sx = dot(v, self.right) / (z * self.k * aspect);
        let sy = dot(v, self.up) / (z * self.k);
        Some((
            [(sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32],
            z,
        ))
    }
}

/// CPU proxy integer-ID render: a deterministic software
/// rasterizer over baked meshes (the exact [`BakedMesh`]
/// arrays the Bevy adapter uploads), at the spike's
/// 576x324 target. For each pixel the frontmost part wins
/// by view depth; ties keep the earlier part in slice
/// order. Triangles with any vertex at/behind the eye are
/// skipped whole (the fixtures render well inside the
/// frustum). No backface culling: closed core meshes make
/// the rule irrelevant except at silhouettes, where any
/// residual edge difference against the GPU is *measured*
/// by [`compare_id_buffers`], never assumed away.
pub fn cpu_render_id(baked: &[(u32, BakedMesh)], camera: &CpuCamera) -> Vec<u32> {
    let mut ids = vec![0u32; (W * H) as usize];
    let mut depth = vec![f32::INFINITY; (W * H) as usize];
    for (render_id, mesh) in baked {
        // Project once per part.
        let mut projected: Vec<Option<([f32; 2], f32)>> = Vec::with_capacity(mesh.positions.len());
        for p in &mesh.positions {
            projected.push(camera.project(*p));
        }
        for tri in mesh.indices.as_chunks::<3>().0 {
            let (a, b, c) = (
                projected[tri[0] as usize],
                projected[tri[1] as usize],
                projected[tri[2] as usize],
            );
            let (Some((pa, za)), Some((pb, zb)), Some((pc, zc))) = (a, b, c) else {
                continue;
            };
            rasterize_triangle(&mut ids, &mut depth, *render_id, pa, pb, pc, [za, zb, zc]);
        }
    }
    ids
}

fn rasterize_triangle(
    ids: &mut [u32],
    depth: &mut [f32],
    render_id: u32,
    pa: [f32; 2],
    pb: [f32; 2],
    pc: [f32; 2],
    zs: [f32; 3],
) {
    let (min_x, max_x) = (pa[0].min(pb[0]).min(pc[0]), pa[0].max(pb[0]).max(pc[0]));
    let (min_y, max_y) = (pa[1].min(pb[1]).min(pc[1]), pa[1].max(pb[1]).max(pc[1]));
    let x0 = (min_x.floor() as i64).clamp(0, W as i64 - 1);
    let x1 = (max_x.ceil() as i64).clamp(0, W as i64 - 1);
    let y0 = (min_y.floor() as i64).clamp(0, H as i64 - 1);
    let y1 = (max_y.ceil() as i64).clamp(0, H as i64 - 1);
    // Barycentric denominators (signed double areas).
    let denom = (pb[1] - pc[1]) * (pa[0] - pc[0]) + (pc[0] - pb[0]) * (pa[1] - pc[1]);
    if denom == 0.0 || !denom.is_finite() {
        return;
    }
    // Perspective-correct depth: interpolate 1/z, invert.
    let inv = [1.0 / zs[0], 1.0 / zs[1], 1.0 / zs[2]];
    for y in y0..=y1 {
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let wa = ((pb[1] - pc[1]) * (px - pc[0]) + (pc[0] - pb[0]) * (py - pc[1])) / denom;
            let wb = ((pc[1] - pa[1]) * (px - pc[0]) + (pa[0] - pc[0]) * (py - pc[1])) / denom;
            let wc = 1.0 - wa - wb;
            if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                continue;
            }
            let iz = wa * inv[0] + wb * inv[1] + wc * inv[2];
            if iz.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                continue;
            }
            let z = 1.0 / iz;
            let idx = (y as usize) * W as usize + x as usize;
            if z < depth[idx] {
                depth[idx] = z;
                ids[idx] = render_id;
            }
        }
    }
}

/// Bakes every part of `scene` (contract validation first)
/// and CPU-renders the result. `only_actor`, when set,
/// renders just that actor's parts (the isolated mask of
/// `measure_group` semantics).
pub fn cpu_render_scene(
    scene: &ResolvedScene,
    camera: &CpuCamera,
    only_actor: Option<&str>,
) -> Result<Vec<u32>, ResolveError> {
    scene.validate()?;
    let mut baked: Vec<(u32, BakedMesh)> = Vec::new();
    for part in &scene.parts {
        if only_actor.is_some_and(|a| a != part.actor) {
            continue;
        }
        let mesh = bake(&part.to_adapter_item()).map_err(|e| ResolveError {
            kind: e.kind(),
            detail: e.detail(),
        })?;
        baked.push((part.render_id, mesh));
    }
    Ok(cpu_render_id(&baked, camera))
}

/// Part-to-actor aggregation map for one resolved scene.
/// Actor render ids are assigned 1, 2, ... in sorted actor
/// order (the determinism `measure_group` reports with).
/// Collapsing a part-ID buffer through this map unions the
/// actor's parts exactly: a pixel carries the actor iff
/// its frontmost part belongs to the actor — the same
/// nearest-hit rule `measure_group` and the lab mask
/// classification count with.
#[derive(Clone, Debug)]
pub struct ActorMap {
    /// Actors in sorted order; actor render id = index + 1.
    pub actors: Vec<String>,
    /// Part render id -> actor name.
    pub part_to_actor: BTreeMap<u32, String>,
}

impl ActorMap {
    /// Builds the map from a scene's parts.
    pub fn from_scene(scene: &ResolvedScene) -> Self {
        let mut actors: Vec<String> = Vec::new();
        let mut part_to_actor: BTreeMap<u32, String> = BTreeMap::new();
        for part in &scene.parts {
            if !actors.contains(&part.actor) {
                actors.push(part.actor.clone());
            }
            part_to_actor.insert(part.render_id, part.actor.clone());
        }
        actors.sort();
        actors.dedup();
        Self {
            actors,
            part_to_actor,
        }
    }

    /// Actor render id (1-based, sorted order), if known.
    pub fn actor_render_id(&self, actor: &str) -> Option<u32> {
        self.actors
            .iter()
            .position(|a| a == actor)
            .map(|i| i as u32 + 1)
    }

    /// Collapses a part-ID buffer to actor render ids.
    /// Background stays 0; an unassigned part id collapses
    /// to 0 here (unknowns are caught on the part buffers
    /// themselves by [`compare_id_buffers`], never hidden
    /// by the collapse).
    pub fn collapse(&self, part_buffer: &[u32]) -> Vec<u32> {
        part_buffer
            .iter()
            .map(|&id| {
                if id == 0 {
                    0
                } else {
                    self.part_to_actor
                        .get(&id)
                        .and_then(|actor| self.actor_render_id(actor))
                        .unwrap_or(0)
                }
            })
            .collect()
    }
}

/// Pixel count of one id in an ID buffer.
pub fn count_id(buffer: &[u32], id: u32) -> u32 {
    buffer.iter().filter(|&&v| v == id).count() as u32
}

/// Per-actor union counts of one actor over its parts,
/// mirroring `transforms::ActorMeasurement` field for
/// field: `isolated_px` from the actor-only render,
/// `visible_px` from the full render (both already
/// collapsed to actor ids), `occluded = isolated -
/// visible` (saturating only against inconsistent inputs;
/// equal inputs always satisfy isolated >= visible).
#[derive(Clone, Debug, PartialEq)]
pub struct ActorCounts {
    /// Semantic actor measured.
    pub actor: String,
    /// Renderable parts carrying the actor.
    pub parts: usize,
    /// Pixels hit by at least one part (union, once).
    pub isolated_px: u32,
    /// Pixels whose frontmost part belongs to the actor.
    pub visible_px: u32,
    /// `isolated_px - visible_px`.
    pub occluded_px: u32,
}

/// Counts one actor from its isolated and full collapsed
/// buffers (actor render ids), with its part count.
pub fn actor_counts(
    collapsed_isolated: &[u32],
    collapsed_full: &[u32],
    map: &ActorMap,
    actor: &str,
    parts: usize,
) -> ActorCounts {
    let id = map.actor_render_id(actor).unwrap_or(0);
    let isolated_px = count_id(collapsed_isolated, id);
    let visible_px = count_id(collapsed_full, id);
    ActorCounts {
        actor: actor.to_string(),
        parts,
        isolated_px,
        visible_px,
        occluded_px: isolated_px.saturating_sub(visible_px),
    }
}

/// Pixel agreement between two same-size ID buffers — the
/// named parity metric of AC1 (part level) and AC3 (actor
/// level, on collapsed buffers). Reported as counts plus
/// the agreement ratio; no threshold is baked in, the
/// evidence rows carry the numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct BufferAgreement {
    /// Pixels with equal ids.
    pub agree_px: u32,
    /// Pixels with different ids.
    pub disagree_px: u32,
    /// Total pixels compared.
    pub total_px: u32,
}

impl BufferAgreement {
    /// Agreeing fraction in 0..=1 (1.0 for empty buffers).
    pub fn ratio(&self) -> f64 {
        if self.total_px == 0 {
            1.0
        } else {
            f64::from(self.agree_px) / f64::from(self.total_px)
        }
    }
}

/// Compares two ID buffers pixel by pixel. Lengths must
/// match (both are the spike target size by construction);
/// a mismatch is asserted, never truncated.
pub fn compare_buffers(a: &[u32], b: &[u32]) -> BufferAgreement {
    assert_eq!(a.len(), b.len(), "buffer lengths differ");
    let mut agree_px = 0u32;
    for (x, y) in a.iter().zip(b.iter()) {
        if x == y {
            agree_px += 1;
        }
    }
    let total_px = a.len() as u32;
    BufferAgreement {
        agree_px,
        disagree_px: total_px - agree_px,
        total_px,
    }
}

/// Part-level CPU/GPU parity: whole-buffer agreement plus
/// per-part counts on both sides and their signed deltas.
#[derive(Clone, Debug, PartialEq)]
pub struct IdParity {
    /// Whole-buffer pixel agreement.
    pub agreement: BufferAgreement,
    /// Part render id -> (cpu_px, gpu_px).
    pub per_part: BTreeMap<u32, (u32, u32)>,
    /// Pixels whose GPU id is neither background nor an
    /// assigned part (must be 0 for a valid mask).
    pub gpu_unknown_px: u32,
    /// Pixels whose CPU id is unassigned (must be 0).
    pub cpu_unknown_px: u32,
}

/// Compares a CPU proxy buffer with a GPU part-ID buffer
/// over the assigned part ids.
pub fn compare_id_buffers(cpu: &[u32], gpu: &[u32], assigned: &[u32]) -> IdParity {
    let agreement = compare_buffers(cpu, gpu);
    let mut per_part: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    for &id in assigned {
        per_part.insert(id, (count_id(cpu, id), count_id(gpu, id)));
    }
    let known = |buffer: &[u32]| {
        buffer
            .iter()
            .filter(|&&v| v != 0 && !assigned.contains(&v))
            .count() as u32
    };
    IdParity {
        agreement,
        per_part,
        gpu_unknown_px: known(gpu),
        cpu_unknown_px: known(cpu),
    }
}

/// A GLB-style skin description as the adapter receives it:
/// joint names in skin order (the order `JOINTS_0` indexes)
/// and one inverse bind matrix per joint (glTF column-major
/// layout, [`Mat4Spec`]). This is data only; nothing is
/// loaded from a file here — the core GLB reader
/// (`src/glb.rs`, SAI-081) is the file boundary, and its
/// skin shape (joint list order plus bind inverses, identity
/// when the accessor is absent) maps onto this struct
/// one-to-one.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbSkinSpec {
    /// Joint names in skin order.
    pub joint_names: Vec<String>,
    /// Inverse bind matrix per joint, same order.
    pub inverse_bind: Vec<Mat4Spec>,
}

/// Rejection of a skin (or its vertex data) by the
/// compatibility gate. Every kind is terminal for the
/// skin: the adapter never falls back to rigid rendering,
/// a guessed joint order, or identity bind inverses.
#[derive(Clone, Debug, PartialEq)]
pub struct SkinError {
    /// Stable rejection kind.
    pub kind: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

impl SkinError {
    fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
    /// One JSON limitation row (the spike's row shape).
    pub fn to_json_row(&self) -> String {
        let escaped = self
            .detail
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', " ");
        format!(
            "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
            self.kind, escaped
        )
    }
}

/// A skin that passed the gate: joint names in core bone
/// order with their inverse bind matrices. Only this type
/// (or the slice inputs re-checked through it) may reach
/// the GPU skinning upload.
#[derive(Clone, Debug, PartialEq)]
pub struct SkinMap {
    /// Joint names in core bone declaration order.
    pub joint_names: Vec<String>,
    /// Inverse bind matrix per joint, same order.
    pub inverse_bind: Vec<Mat4Spec>,
}

/// Maximum bind-pose error of a skin against core rest
/// worlds: `(max translation distance_m, max linear element
/// difference)`. Assumes equal lengths (the gate checks
/// counts before calling); extra entries are ignored.
pub fn bind_pose_max_error(skin: &GlbSkinSpec, core_rest_worlds: &[AffineSpec]) -> (f32, f32) {
    let mut max_t = 0.0_f32;
    let mut max_l = 0.0_f32;
    for (ibm, rest) in skin.inverse_bind.iter().zip(core_rest_worlds.iter()) {
        let Some(bind) = mat4_inverse(ibm) else {
            return (f32::INFINITY, f32::INFINITY);
        };
        let bt = mat4_translation(&bind);
        let dt = ((bt[0] - rest.translation[0]).powi(2)
            + (bt[1] - rest.translation[1]).powi(2)
            + (bt[2] - rest.translation[2]).powi(2))
        .sqrt();
        max_t = max_t.max(dt);
        let rows = mat4_linear_rows(&bind);
        for (r, row) in rows.iter().enumerate() {
            for (c, value) in row.iter().enumerate() {
                max_l = max_l.max((*value - rest.linear[r][c]).abs());
            }
        }
    }
    (max_t, max_l)
}

/// The compatibility gate of AC2: a GLB-style skin may use
/// Bevy GPU skinning only when it matches the core rig
/// exactly — same joint count, same names in the same
/// order (core bone ids in declaration order), finite and
/// invertible inverse bind matrices, and a bind pose that
/// reproduces the core rest-pose FK worlds within
/// [`BIND_TRANSLATION_TOLERANCE_M`] / [`BIND_LINEAR_TOLERANCE`].
/// Checks run in that fixed order so the first rejection
/// kind is deterministic.
pub fn check_skin_compatibility(
    core_bones: &[String],
    core_rest_worlds: &[AffineSpec],
    skin: &GlbSkinSpec,
) -> Result<SkinMap, SkinError> {
    if skin.joint_names.len() != core_bones.len() || skin.inverse_bind.len() != core_bones.len() {
        return Err(SkinError::new(
            "skin_joint_count_mismatch",
            format!(
                "skin declares {} joints and {} bind inverses but the core rig has {} bones; counts must match exactly",
                skin.joint_names.len(),
                skin.inverse_bind.len(),
                core_bones.len()
            ),
        ));
    }
    let mut seen: Vec<&str> = Vec::with_capacity(skin.joint_names.len());
    for (i, name) in skin.joint_names.iter().enumerate() {
        if seen.contains(&name.as_str()) {
            return Err(SkinError::new(
                "skin_duplicate_joint",
                format!("joint name {name:?} is declared twice (skin index {i})"),
            ));
        }
        seen.push(name.as_str());
    }
    for (i, (joint, bone)) in skin.joint_names.iter().zip(core_bones.iter()).enumerate() {
        if joint != bone {
            return Err(SkinError::new(
                "skin_joint_name_mismatch",
                format!(
                    "skin joint {i} is {joint:?} but core bone {i} is {bone:?}; joint order must match the rig exactly"
                ),
            ));
        }
    }
    for (i, ibm) in skin.inverse_bind.iter().enumerate() {
        if ibm.iter().flatten().any(|v| !v.is_finite()) {
            return Err(SkinError::new(
                "skin_nonfinite_inverse_bind",
                format!(
                    "inverse bind matrix {i} ({}) has a non-finite entry",
                    skin.joint_names[i]
                ),
            ));
        }
        if mat4_inverse(ibm).is_none() {
            return Err(SkinError::new(
                "skin_singular_inverse_bind",
                format!(
                    "inverse bind matrix {i} ({}) is singular and has no bind pose",
                    skin.joint_names[i]
                ),
            ));
        }
    }
    let (max_t, max_l) = bind_pose_max_error(skin, core_rest_worlds);
    if max_t > BIND_TRANSLATION_TOLERANCE_M || max_l > BIND_LINEAR_TOLERANCE {
        return Err(SkinError::new(
            "skin_bind_pose_mismatch",
            format!(
                "bind pose disagrees with the core rest pose (translation error {max_t:.6} m over {BIND_TRANSLATION_TOLERANCE_M} m, linear error {max_l:.6} over {BIND_LINEAR_TOLERANCE}); refusing to skin against a different bind pose"
            ),
        ));
    }
    Ok(SkinMap {
        joint_names: skin.joint_names.clone(),
        inverse_bind: skin.inverse_bind.clone(),
    })
}

/// [`check_skin_compatibility`] against a core rig and its
/// rest-pose FK worlds: bone ids and worlds in rig
/// declaration order (the order `RigWorld::bones` preserves).
pub fn check_skin_against_rig(
    rig: &Rig,
    rest_world: &RigWorld,
    skin: &GlbSkinSpec,
) -> Result<SkinMap, SkinError> {
    let bones: Vec<String> = rig
        .bones
        .iter()
        .map(|b| b.id.as_str().to_string())
        .collect();
    let worlds: Vec<AffineSpec> = rig
        .bones
        .iter()
        .map(|b| {
            let bw = rest_world
                .bone(b.id.as_str())
                .unwrap_or_else(|| panic!("rest world carries bone {}", b.id));
            AffineSpec::from_core(&bw.world)
        })
        .collect();
    check_skin_compatibility(&bones, &worlds, skin)
}

/// Validates per-vertex skin data against a gated skin:
/// every joint index must name a gated joint, every weight
/// must be finite and non-negative, and each vertex must
/// carry positive total weight (the blend normalizes by
/// the sum, so any positive sum is exact; a zero or
/// negative sum has no defined pose). Lengths must agree
/// with the vertex count the caller is about to skin.
pub fn validate_skinned_vertices(
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
    joint_count: usize,
) -> Result<(), SkinError> {
    if joints.len() != weights.len() {
        return Err(SkinError::new(
            "skin_vertex_data_mismatch",
            format!(
                "{} joint rows but {} weight rows",
                joints.len(),
                weights.len()
            ),
        ));
    }
    for (v, (js, ws)) in joints.iter().zip(weights.iter()).enumerate() {
        let mut sum = 0.0_f32;
        for k in 0..4 {
            if usize::from(js[k]) >= joint_count {
                return Err(SkinError::new(
                    "skin_vertex_joint_out_of_range",
                    format!(
                        "vertex {v} references joint {} but the skin has {joint_count} joints",
                        js[k]
                    ),
                ));
            }
            if !ws[k].is_finite() || ws[k] < 0.0 {
                return Err(SkinError::new(
                    "skin_vertex_weights_invalid",
                    format!(
                        "vertex {v} weight {k} is {} (weights must be finite and non-negative)",
                        ws[k]
                    ),
                ));
            }
            sum += ws[k];
        }
        if sum.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !sum.is_finite() {
            return Err(SkinError::new(
                "skin_vertex_weights_invalid",
                format!("vertex {v} carries no positive weight"),
            ));
        }
    }
    Ok(())
}

/// Skin matrices `W_j * IBM_j` from resolved joint worlds
/// (rigid affines, e.g. FK or track output in gate order)
/// and a gated skin. Count mismatch rejects: the world's
/// joint order is the caller's resolution order, never
/// re-sorted here.
pub fn skin_matrices(
    joint_worlds: &[AffineSpec],
    map: &SkinMap,
) -> Result<Vec<Mat4Spec>, SkinError> {
    if joint_worlds.len() != map.joint_names.len() {
        return Err(SkinError::new(
            "skin_joint_count_mismatch",
            format!(
                "{} resolved joint worlds for {} gated joints",
                joint_worlds.len(),
                map.joint_names.len()
            ),
        ));
    }
    Ok(joint_worlds
        .iter()
        .zip(map.inverse_bind.iter())
        .map(|(w, ibm)| mat4_mul(&mat4_from_affine(w), ibm))
        .collect())
}

/// Reference linear blend skinning: each bind-space point
/// is transformed by every weighted skin matrix and the
/// results are blended with weights normalized by their
/// sum (glTF `JOINTS_0`/`WEIGHTS_0` semantics; vertex data
/// must have passed [`validate_skinned_vertices`]). At the
/// bind pose every skin matrix is the identity, so the
/// output equals the input — the identity the gate's
/// bind-pose check and the AC2 tests rely on. This mirrors
/// the GPU vertex-shader math Bevy runs for a `SkinnedMesh`
/// so CPU-proxy and GPU silhouettes compare like for like.
pub fn skin_vertices(
    positions: &[[f32; 3]],
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
    matrices: &[Mat4Spec],
) -> Result<Vec<[f32; 3]>, SkinError> {
    validate_skinned_vertices(joints, weights, matrices.len())?;
    if joints.len() != positions.len() {
        return Err(SkinError::new(
            "skin_vertex_data_mismatch",
            format!(
                "{} positions but {} skin rows",
                positions.len(),
                joints.len()
            ),
        ));
    }
    let mut out: Vec<[f32; 3]> = Vec::with_capacity(positions.len());
    for (p, (js, ws)) in positions.iter().zip(joints.iter().zip(weights.iter())) {
        let sum: f32 = ws.iter().sum();
        let mut acc = [0.0_f32; 3];
        for k in 0..4 {
            if ws[k] == 0.0 {
                continue;
            }
            let q = mat4_apply_point(&matrices[usize::from(js[k])], *p);
            let w = ws[k] / sum;
            acc[0] += w * q[0];
            acc[1] += w * q[1];
            acc[2] += w * q[2];
        }
        out.push(acc);
    }
    Ok(out)
}

/// Skins a whole bind-space mesh (positions and normals)
/// with reference LBS. Normals are blended with the same
/// weighted linear parts and renormalized; a vertex whose
/// blended normal collapses keeps its bind normal (the ID
/// parity this feeds never reads normals — the GPU RGB
/// path computes its own skinned normals in-shader).
pub fn skin_baked_mesh(
    bind: &BakedMesh,
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
    matrices: &[Mat4Spec],
) -> Result<BakedMesh, SkinError> {
    let positions = skin_vertices(&bind.positions, joints, weights, matrices)?;
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(bind.normals.len());
    for (idx, (js, ws)) in joints.iter().zip(weights.iter()).enumerate() {
        let n = bind.normals[idx];
        let sum: f32 = ws.iter().sum();
        let mut acc = [0.0_f32; 3];
        for k in 0..4 {
            if ws[k] == 0.0 {
                continue;
            }
            let m = &matrices[usize::from(js[k])];
            let rows = mat4_linear_rows(m);
            let w = ws[k] / sum;
            for r in 0..3 {
                acc[r] += w * (rows[r][0] * n[0] + rows[r][1] * n[1] + rows[r][2] * n[2]);
            }
        }
        let len = (acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2]).sqrt();
        if len.is_finite() && len > 0.0 {
            normals.push([acc[0] / len, acc[1] / len, acc[2] / len]);
        } else {
            normals.push(n);
        }
    }
    Ok(BakedMesh {
        positions,
        normals,
        indices: bind.indices.clone(),
    })
}

/// One skinned mesh ready for both renderers: bind-space
/// geometry plus per-vertex joints/weights, the gated
/// inverse binds, and the resolved joint worlds of the
/// instant to draw (gate order). The CPU side skins it
/// with [`skin_baked_mesh`]; the GPU side uploads it as a
/// Bevy `SkinnedMesh` (see `procedural.rs`).
#[derive(Clone, Debug)]
pub struct SkinScene {
    /// Integer-mask render id of the skinned mesh.
    pub render_id: u32,
    /// Semantic actor the skinned mesh belongs to.
    pub actor: String,
    /// Bind-space mesh (world at bind pose, indices shared).
    pub bind: BakedMesh,
    /// Per-vertex joint indices (`JOINTS_0` rows).
    pub joints: Vec<[u16; 4]>,
    /// Per-vertex weights (`WEIGHTS_0` rows).
    pub weights: Vec<[f32; 4]>,
    /// Gated inverse bind matrices, joint order.
    pub inverse_bind: Vec<Mat4Spec>,
    /// Resolved joint worlds at the draw instant, same order.
    pub joint_worlds: Vec<AffineSpec>,
    /// Joint names, same order (the gate's identity).
    pub joint_names: Vec<String>,
}

impl SkinScene {
    /// The gated skin of this scene (rebuilt from its
    /// stored fields; construction sites only build scenes
    /// from a passed gate, this accessor never widens it).
    pub fn skin_map(&self) -> SkinMap {
        SkinMap {
            joint_names: self.joint_names.clone(),
            inverse_bind: self.inverse_bind.clone(),
        }
    }

    /// CPU-reference posed mesh at this scene's resolved
    /// joint worlds.
    pub fn posed_baked(&self) -> Result<BakedMesh, SkinError> {
        let matrices = skin_matrices(&self.joint_worlds, &self.skin_map())?;
        skin_baked_mesh(&self.bind, &self.joints, &self.weights, &matrices)
    }
}

/// Error while assembling the shared SAI-091 fixture.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureError {
    /// Stable rejection kind.
    pub kind: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

impl From<ResolveError> for FixtureError {
    fn from(e: ResolveError) -> Self {
        Self {
            kind: e.kind,
            detail: e.detail,
        }
    }
}
impl From<SkinError> for FixtureError {
    fn from(e: SkinError) -> Self {
        Self {
            kind: e.kind,
            detail: e.detail,
        }
    }
}
impl From<AdapterError> for FixtureError {
    fn from(e: AdapterError) -> Self {
        Self {
            kind: e.kind(),
            detail: e.detail(),
        }
    }
}

/// Max absolute element difference between two affines
/// (linear entries and translation), the tolerance metric
/// for FK-vs-track world comparisons.
pub fn affine_max_diff(a: &AffineSpec, b: &AffineSpec) -> f32 {
    let mut d = 0.0_f32;
    for r in 0..3 {
        for c in 0..3 {
            d = d.max((a.linear[r][c] - b.linear[r][c]).abs());
        }
        d = d.max((a.translation[r] - b.translation[r]).abs());
    }
    d
}

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn fixture_instance(
    id: &str,
    size: Option<[f32; 3]>,
    radius: Option<f32>,
    position: [f32; 3],
    parent: Option<&str>,
    actor: &str,
    part: &str,
) -> Instance {
    Instance {
        id: id.to_string(),
        // Fixture forms derive from the declared extent:
        // a sized instance is a box, a radius-only one a sphere.
        form: if size.is_some() {
            saiakera::modules::Form::Box
        } else {
            saiakera::modules::Form::Sphere
        },
        size,
        radius,
        position,
        parent: parent.map(str::to_string),
        trajectory: None,
        transform: None,
        actor: Some(actor.to_string()),
        part: Some(part.to_string()),
        representation: None,
    }
}

/// The shared SAI-091 fixture: one hero actor (torso bone,
/// swinging arm bone, rigid tool attachment) plus a pier
/// occluder, resolved three ways (FK pose, directed-track
/// endpoint, SAI-070 rest) and skinned by a gate-compatible
/// two-joint limb. Camera is the Puerto F72@500 arrangement
/// (`scene::View` eye, spike target), so the fixture reads
/// in the same frame as the proven Puerto parity rows.
#[derive(Clone, Debug)]
pub struct Fixture {
    /// Canonical scene the rig validates against.
    pub assembly: Assembly,
    /// Hero rig (bones torso/arm, joint j-arm, tool attach).
    pub rig: Rig,
    /// Swing pose: arm revolute -35 degrees about Z.
    pub pose: Pose,
    /// FK worlds at `pose` (the rigid-path resolution).
    pub fk_world: RigWorld,
    /// Max element difference FK vs track sample at t=0.5s.
    pub track_fk_max_diff: f32,
    /// The directed-track endpoint frame (t = 0.5 s) the
    /// FK comparison and the track-source tests read.
    pub track_frame: ResolvedFrame,
    /// Rigid parts: hero FK parts (ids 1..3) plus pier (4).
    pub scene: ResolvedScene,
    /// Meshes keyed by instance id.
    pub meshes: BTreeMap<String, CoreMesh>,
    /// Core camera basis of the fixture camera.
    pub camera: ResolvedCamera,
    /// Gate-compatible GLB-style skin over the hero bones.
    pub glb_skin: GlbSkinSpec,
    /// The passed gate for `glb_skin`.
    pub skin_map: SkinMap,
    /// Skinned limb posed at `pose` joint worlds.
    pub skin: SkinScene,
}

/// Swing angle of the fixture pose, degrees about Z.
pub const FIXTURE_SWING_DEG: f32 = -35.0;
/// Render id of the skinned limb in the fixture.
pub const FIXTURE_SKIN_RENDER_ID: u32 = 10;

/// Builds the fixture, resolving every source through the
/// product core (FK, directed bake, SAI-070 validation).
/// Any core rejection surfaces as a [`FixtureError`]; the
/// fixture itself is a test/runner convenience, never a
/// second resolution path.
pub fn build_fixture() -> Result<Fixture, FixtureError> {
    use saiakera::geometry::{ShapeDescriptor, meshgen};
    use saiakera::modules::{Camera as ModuleCamera, CameraMode, Road};
    use saiakera::motion::bake::{BakeLimits, DirectedBakeRequest, bake_directed};

    let view = saiakera::scene::View::new(72, 120, 24, 500);
    let eye = view.eye.to_array();
    let assembly = Assembly {
        version: 1,
        name: "sai091-resolved".to_string(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-6.0, 6.0],
        },
        camera: ModuleCamera {
            eye,
            eye_end: None,
            target: [0.0, 2.32, -2.0],
            target_actor: None,
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Fixed,
        },
        subject: "torso-1".to_string(),
        rig: None,
        clip: None,
        motion_track: None,
        instances: vec![
            fixture_instance(
                "torso-1",
                Some([0.7, 1.4, 0.5]),
                None,
                [0.0, 1.6, -2.0],
                None,
                "hero",
                "torso",
            ),
            fixture_instance(
                "arm-1",
                None,
                Some(0.28),
                [1.0, 0.0, 0.0],
                Some("torso-1"),
                "hero",
                "arm",
            ),
            fixture_instance(
                "tool-1",
                Some([0.34, 0.34, 0.34]),
                None,
                [5.0, 5.0, 5.0],
                None,
                "hero",
                "tool",
            ),
            fixture_instance(
                "pier-1",
                Some([0.5, 2.6, 0.4]),
                None,
                [0.55, 2.0, -0.6],
                None,
                "pier",
                "pier",
            ),
        ],
    };
    let rig = Rig {
        bones: vec![
            Bone::new("torso", "torso-1", None, meters(0.0, 1.6, -2.0)),
            Bone::new(
                "arm",
                "arm-1",
                Some(BoneId::new("torso")),
                meters(1.0, 0.0, 0.0),
            ),
        ],
        joints: vec![Joint {
            id: JointId::new("j-arm"),
            parent_bone: BoneId::new("torso"),
            child_bone: BoneId::new("arm"),
            kind: JointKind::Revolute {
                axis: [0.0, 0.0, 1.0],
                min: Radian::from_degrees(-180.0),
                max: Radian::from_degrees(180.0),
            },
        }],
        attachments: vec![saiakera::motion::rig::Attachment::new(
            "tool",
            "torso",
            "tool-1",
            meters(0.0, 1.0, 0.0),
        )],
    };

    let mut pose = Pose::default();
    pose.values.insert(
        JointId::new("j-arm"),
        JointValue::Angle(Radian::from_degrees(FIXTURE_SWING_DEG)),
    );

    // Core-side validation of the whole fixture contract.
    let fail = |kind: &'static str, detail: String| FixtureError { kind, detail };
    assembly.validate().map_err(|e| fail(e.code, e.message))?;
    rig.validate().map_err(|e| fail(e.code, e.message))?;
    rig.validate_against(&assembly)
        .map_err(|e| fail(e.code, e.message))?;

    // Meshes keyed by instance (SAI-069 generation).
    let generate_mesh = |descriptor: &ShapeDescriptor| {
        meshgen::generate(descriptor, &Budget::default()).map_err(|e| fail(e.code, e.message))
    };
    let mut meshes: BTreeMap<String, CoreMesh> = BTreeMap::new();
    meshes.insert(
        "torso-1".to_string(),
        generate_mesh(&ShapeDescriptor::Box {
            size: [Meter(0.7), Meter(1.4), Meter(0.5)],
        })?,
    );
    meshes.insert(
        "arm-1".to_string(),
        generate_mesh(&ShapeDescriptor::Sphere {
            radius: Meter(0.28),
            segments: 32,
            rings: 24,
        })?,
    );
    meshes.insert(
        "tool-1".to_string(),
        generate_mesh(&ShapeDescriptor::Box {
            size: [Meter(0.34), Meter(0.34), Meter(0.34)],
        })?,
    );
    meshes.insert(
        "pier-1".to_string(),
        generate_mesh(&ShapeDescriptor::Box {
            size: [Meter(0.5), Meter(2.6), Meter(0.4)],
        })?,
    );
    let mut colors: BTreeMap<String, [f32; 4]> = BTreeMap::new();
    colors.insert("torso-1".to_string(), [0.95, 0.25, 0.2, 1.0]);
    colors.insert("arm-1".to_string(), [0.98, 0.55, 0.15, 1.0]);
    colors.insert("tool-1".to_string(), [0.95, 0.85, 0.15, 1.0]);
    colors.insert("pier-1".to_string(), [0.2, 0.35, 0.95, 1.0]);
    let fallback = [0.8, 0.8, 0.8, 1.0];

    // FK resolution at the swing pose (rigid path).
    let fk_world = rig
        .evaluate_on(&assembly, &pose)
        .map_err(|e| fail(e.code, e.message))?;
    let mut scene = ResolvedScene::from_fk(&fk_world, &meshes, &colors, fallback)?;
    // Pier occluder: a fixed resolved placement (identity
    // rotation at its declared position), id 4 fresh.
    scene.extend_with(vec![PartSpec {
        render_id: 4,
        actor: "pier".to_string(),
        part: "pier".to_string(),
        source_kind: "resolved_instance",
        source_id: "pier-1".to_string(),
        instance: "pier-1".to_string(),
        mesh: meshes.get("pier-1").expect("pier mesh").clone(),
        world: AffineSpec::from_translation([0.55, 2.0, -0.6]),
        base_color_srgb: colors["pier-1"],
        transparent: false,
    }]);
    scene.validate()?;

    // Directed-track resolution of the same swing: clip
    // rest -> swing over 0.5 s, baked at 0.05 s steps; the
    // endpoint sample must reproduce the FK worlds.
    let clip = ClipDef::new(
        "swing",
        0.5,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::default()),
            Keyframe::new(0.5, pose.clone()),
        ],
    );
    let request = DirectedBakeRequest::new("sai-091-fixture", rig.clone(), clip, 0.05, 10);
    let track =
        bake_directed(&request, &BakeLimits::default()).map_err(|e| fail(e.code, e.message))?;
    let frame = track
        .sample_exact(10)
        .map_err(|e| fail(e.code, e.message))?;
    let mut track_fk_max_diff = 0.0_f32;
    for bone in &fk_world.bones {
        let fk_spec = AffineSpec::from_core(&bone.world);
        let track_affine = frame
            .affine_of(bone.bone.as_str())
            .ok_or_else(|| fail("missing_body", format!("track lacks {}", bone.bone)))?;
        let track_spec = AffineSpec::from_core(&track_affine);
        track_fk_max_diff = track_fk_max_diff.max(affine_max_diff(&fk_spec, &track_spec));
    }

    // GLB-style skin authored from the rest-pose FK worlds:
    // inverse binds are the rigid inverses, so the gate's
    // bind-pose check must pass with ~zero error.
    let rest_world = rig
        .evaluate_on(&assembly, &Pose::default())
        .map_err(|e| fail(e.code, e.message))?;
    let mut glb_skin = GlbSkinSpec {
        joint_names: vec!["torso".to_string(), "arm".to_string()],
        inverse_bind: Vec::new(),
    };
    for name in ["torso", "arm"] {
        let rest = rest_world
            .bone(name)
            .unwrap_or_else(|| panic!("rest bone {name}"));
        let rest_spec = AffineSpec::from_core(&rest.world);
        let inv = inverse_rigid_affine(&rest_spec).ok_or_else(|| {
            fail(
                "singular_rest",
                format!("rest world of {name} is not rigid"),
            )
        })?;
        glb_skin.inverse_bind.push(mat4_from_affine(&inv));
    }
    let skin_map = check_skin_against_rig(&rig, &rest_world, &glb_skin)?;

    // Bind-space limb: a thin box from the torso joint
    // (world origin of the torso bone) through the arm
    // joint at x = 1, with a linear weight blend across the
    // elbow band x in [0.8, 1.2].
    let limb = generate_mesh(&ShapeDescriptor::Box {
        size: [Meter(2.2), Meter(0.4), Meter(0.4)],
    })?;
    let offset = [1.1_f32, 1.6, -2.0];
    let bind_positions: Vec<[f32; 3]> = limb
        .vertices
        .iter()
        .map(|v| {
            [
                v.position[0] + offset[0],
                v.position[1] + offset[1],
                v.position[2] + offset[2],
            ]
        })
        .collect();
    let mut joints: Vec<[u16; 4]> = Vec::with_capacity(bind_positions.len());
    let mut weights: Vec<[f32; 4]> = Vec::with_capacity(bind_positions.len());
    for p in &bind_positions {
        let w_arm = ((p[0] - 0.8) / 0.4).clamp(0.0, 1.0);
        joints.push([0, 1, 0, 0]);
        weights.push([1.0 - w_arm, w_arm, 0.0, 0.0]);
    }
    let bind = BakedMesh {
        positions: bind_positions,
        normals: limb.vertices.iter().map(|v| v.normal).collect(),
        indices: limb.indices.clone(),
    };
    let joint_worlds: Vec<AffineSpec> = ["torso", "arm"]
        .iter()
        .map(|name| {
            AffineSpec::from_core(
                &fk_world
                    .bone(name)
                    .unwrap_or_else(|| panic!("posed bone {name}"))
                    .world,
            )
        })
        .collect();
    let skin = SkinScene {
        render_id: FIXTURE_SKIN_RENDER_ID,
        actor: "hero".to_string(),
        bind,
        joints,
        weights,
        inverse_bind: skin_map.inverse_bind.clone(),
        joint_worlds,
        joint_names: skin_map.joint_names.clone(),
    };

    let camera = ResolvedCamera::new(&assembly.camera).map_err(|e| fail(e.code, e.message))?;

    Ok(Fixture {
        assembly,
        rig,
        pose,
        fk_world,
        track_fk_max_diff,
        track_frame: frame,
        scene,
        meshes,
        camera,
        glb_skin,
        skin_map,
        skin,
    })
}

/// One gate probe: a mutated skin, its expected rejection
/// kind (`None` = must accept), and the gate's actual
/// verdict. Used by the CPU runner rows and the tests.
pub struct GateProbe {
    /// Probe name for reports.
    pub name: &'static str,
    /// Expected rejection kind, or `None` when it must pass.
    pub expected_kind: Option<&'static str>,
    /// Actual gate verdict.
    pub result: Result<SkinMap, SkinError>,
}

/// The spec's gate battery: the compatible skin plus one
/// mutation per rejection kind, each built from the
/// fixture's own accepted skin so exactly one rule breaks
/// per probe.
pub fn skin_gate_probes(fixture: &Fixture) -> Vec<GateProbe> {
    let base = &fixture.glb_skin;
    let run = |skin: GlbSkinSpec| {
        check_skin_compatibility(
            &base.joint_names,
            &fixture
                .rig
                .bones
                .iter()
                .map(|b| {
                    AffineSpec::from_core(
                        &fixture
                            .rig
                            .evaluate_on(&fixture.assembly, &Pose::default())
                            .expect("rest evaluates")
                            .bone(b.id.as_str())
                            .expect("rest bone")
                            .world,
                    )
                })
                .collect::<Vec<_>>(),
            &skin,
        )
    };
    let mut count = base.clone();
    count.joint_names.pop();
    count.inverse_bind.pop();
    let mut duplicate = base.clone();
    duplicate.joint_names[1] = duplicate.joint_names[0].clone();
    let mut swapped = base.clone();
    swapped.joint_names.swap(0, 1);
    let mut nonfinite = base.clone();
    nonfinite.inverse_bind[0][0][0] = f32::NAN;
    let mut singular = base.clone();
    singular.inverse_bind[1] = [[0.0; 4]; 4];
    let bind0 = mat4_inverse(&base.inverse_bind[0]).expect("fixture bind invertible");
    let mut shifted_world = AffineSpec {
        linear: mat4_linear_rows(&bind0),
        translation: mat4_translation(&bind0),
    };
    shifted_world.translation[0] += 0.5;
    let mut shifted = base.clone();
    shifted.inverse_bind[0] =
        mat4_from_affine(&inverse_rigid_affine(&shifted_world).expect("shifted world is rigid"));
    vec![
        GateProbe {
            name: "compatible",
            expected_kind: None,
            result: run(base.clone()),
        },
        GateProbe {
            name: "count_mismatch",
            expected_kind: Some("skin_joint_count_mismatch"),
            result: run(count),
        },
        GateProbe {
            name: "duplicate_joint",
            expected_kind: Some("skin_duplicate_joint"),
            result: run(duplicate),
        },
        GateProbe {
            name: "name_mismatch_order",
            expected_kind: Some("skin_joint_name_mismatch"),
            result: run(swapped),
        },
        GateProbe {
            name: "nonfinite_inverse_bind",
            expected_kind: Some("skin_nonfinite_inverse_bind"),
            result: run(nonfinite),
        },
        GateProbe {
            name: "singular_inverse_bind",
            expected_kind: Some("skin_singular_inverse_bind"),
            result: run(singular),
        },
        GateProbe {
            name: "bind_pose_mismatch",
            expected_kind: Some("skin_bind_pose_mismatch"),
            result: run(shifted),
        },
    ]
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

/// CPU-only SAI-091 evidence (no device): resolved-input
/// inventory, CPU proxy counts, the core-measure
/// cross-check at rest, the gate battery and the LBS
/// bind/pose checks. The GPU mode (`resolved`) prints the
/// same rows plus the CPU-vs-GPU comparisons; this mode is
/// the honest fallback evidence when no device exists.
pub fn run_resolved_cpu() -> i32 {
    let fixture = match build_fixture() {
        Ok(f) => f,
        Err(e) => {
            println!(
                "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
                e.kind,
                json_escape(&e.detail)
            );
            return 2;
        }
    };
    let camera = CpuCamera::from_resolved(&fixture.camera);
    let parts_json: Vec<String> = fixture
        .scene
        .parts
        .iter()
        .map(|p| {
            format!(
                "{{\"render_id\":{},\"instance\":\"{}\",\"actor\":\"{}\",\"part\":\"{}\",\"source_kind\":\"{}\",\"source_id\":\"{}\"}}",
                p.render_id,
                json_escape(&p.instance),
                json_escape(&p.actor),
                json_escape(&p.part),
                p.source_kind,
                json_escape(&p.source_id)
            )
        })
        .collect();
    // Source-agreement reads: converted parts vs the FK
    // worlds they came from (exact copies), and track-frame
    // parts vs FK parts (the cross-source tolerance).
    let mut fk_parts_max_diff = 0.0_f32;
    for part in fixture
        .scene
        .parts
        .iter()
        .filter(|p| p.source_kind == "bone" || p.source_kind == "attachment")
    {
        let world = if part.source_kind == "bone" {
            &fixture
                .fk_world
                .bone(&part.source_id)
                .expect("fk bone")
                .world
        } else {
            &fixture
                .fk_world
                .attachment(&part.source_id)
                .expect("fk attachment")
                .world
        };
        fk_parts_max_diff =
            fk_parts_max_diff.max(affine_max_diff(&part.world, &AffineSpec::from_core(world)));
    }
    let track_identity = identity_from_rig(&fixture.rig, Some(&fixture.assembly));
    let track_scene = ResolvedScene::from_track_frame(
        &fixture.track_frame,
        &track_identity,
        &fixture.meshes,
        &BTreeMap::new(),
        [0.8, 0.8, 0.8, 1.0],
    )
    .expect("track frame converts in runner");
    let mut track_parts_max_diff = 0.0_f32;
    for (track_part, fk_part) in track_scene.parts.iter().zip(fixture.scene.parts.iter()) {
        track_parts_max_diff =
            track_parts_max_diff.max(affine_max_diff(&track_part.world, &fk_part.world));
    }
    println!(
        "{{\"row\":\"resolved_input\",\"mode\":\"resolved-cpu\",\"pose_joints\":{},\"sources\":[\"fk_rigworld\",\"motiontrack_sample_exact_10\",\"core_resolved\"],\"track_fk_max_diff\":{:.8},\"fk_parts_max_diff\":{:.8},\"track_parts_max_diff\":{:.8},\"parts\":[{}]}}",
        fixture.pose.values.len(),
        fixture.track_fk_max_diff,
        fk_parts_max_diff,
        track_parts_max_diff,
        parts_json.join(",")
    );

    let full = match cpu_render_scene(&fixture.scene, &camera, None) {
        Ok(b) => b,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };
    let hero_iso =
        cpu_render_scene(&fixture.scene, &camera, Some("hero")).expect("hero isolated render");
    let pier_iso =
        cpu_render_scene(&fixture.scene, &camera, Some("pier")).expect("pier isolated render");
    let map = ActorMap::from_scene(&fixture.scene);
    let hero = actor_counts(
        &map.collapse(&hero_iso),
        &map.collapse(&full),
        &map,
        "hero",
        fixture
            .scene
            .parts
            .iter()
            .filter(|p| p.actor == "hero")
            .count(),
    );
    let pier = actor_counts(
        &map.collapse(&pier_iso),
        &map.collapse(&full),
        &map,
        "pier",
        fixture
            .scene
            .parts
            .iter()
            .filter(|p| p.actor == "pier")
            .count(),
    );
    println!(
        "{{\"row\":\"actor_mask_cpu\",\"mode\":\"resolved-cpu\",\"hero\":{{\"parts\":{},\"isolated_px\":{},\"visible_px\":{},\"occluded_px\":{}}},\"pier\":{{\"parts\":{},\"isolated_px\":{},\"visible_px\":{},\"occluded_px\":{}}}}}",
        hero.parts,
        hero.isolated_px,
        hero.visible_px,
        hero.occluded_px,
        pier.parts,
        pier.isolated_px,
        pier.visible_px,
        pier.occluded_px
    );

    // Cross-check: CPU proxy at the SAI-070 rest pose vs
    // the core oracle measure for the same scene/camera.
    let resolved_rest = saiakera::modules::resolve(&fixture.assembly);
    let rest_scene = ResolvedScene::from_core_resolved(
        &resolved_rest,
        &fixture.meshes,
        &BTreeMap::new(),
        [0.8, 0.8, 0.8, 1.0],
    )
    .and_then(|s| {
        s.validate()?;
        Ok(s)
    });
    let core_vs_cpu = match rest_scene {
        Ok(rest_scene) => {
            let rest_full = cpu_render_scene(&rest_scene, &camera, None).expect("rest full render");
            let rest_iso =
                cpu_render_scene(&rest_scene, &camera, Some("hero")).expect("rest isolated render");
            let rest_map = ActorMap::from_scene(&rest_scene);
            let proxy = actor_counts(
                &rest_map.collapse(&rest_iso),
                &rest_map.collapse(&rest_full),
                &rest_map,
                "hero",
                3,
            );
            let core = saiakera::modules::transforms::measure_actor(
                &resolved_rest,
                &fixture.camera,
                "hero",
            );
            format!(
                "{{\"row\":\"cpu_vs_core_measure\",\"mode\":\"resolved-cpu\",\"actor\":\"hero\",\"proxy_isolated_px\":{},\"core_isolated_px\":{},\"delta_isolated_px\":{},\"proxy_visible_px\":{},\"core_visible_px\":{},\"delta_visible_px\":{}}}",
                proxy.isolated_px,
                core.isolated_px,
                proxy.isolated_px as i64 - core.isolated_px as i64,
                proxy.visible_px,
                core.visible_px,
                proxy.visible_px as i64 - core.visible_px as i64
            )
        }
        Err(e) => e.to_json_row(),
    };
    println!("{core_vs_cpu}");

    // Gate battery.
    let probes = skin_gate_probes(&fixture);
    let probes_json: Vec<String> = probes
        .iter()
        .map(|p| match (&p.result, p.expected_kind) {
            (Ok(_), None) => format!(
                "{{\"name\":\"{}\",\"accepted\":true,\"expected\":\"accept\"}}",
                p.name
            ),
            (Err(e), Some(kind)) => format!(
                "{{\"name\":\"{}\",\"accepted\":false,\"kind\":\"{}\",\"expected\":\"{}\",\"match\":{}}}",
                p.name,
                e.kind,
                kind,
                e.kind == kind
            ),
            (Ok(_), Some(kind)) => format!(
                "{{\"name\":\"{}\",\"accepted\":true,\"expected\":\"{}\",\"match\":false}}",
                p.name, kind
            ),
            (Err(e), None) => format!(
                "{{\"name\":\"{}\",\"accepted\":false,\"kind\":\"{}\",\"expected\":\"accept\",\"match\":false}}",
                p.name, e.kind
            ),
        })
        .collect();
    let rest_worlds: Vec<AffineSpec> = fixture
        .rig
        .bones
        .iter()
        .map(|b| {
            AffineSpec::from_core(
                &fixture
                    .rig
                    .evaluate_on(&fixture.assembly, &Pose::default())
                    .expect("rest evaluates")
                    .bone(b.id.as_str())
                    .expect("rest bone")
                    .world,
            )
        })
        .collect();
    let (bind_t, bind_l) = bind_pose_max_error(&fixture.glb_skin, &rest_worlds);
    println!(
        "{{\"row\":\"skin_gate\",\"mode\":\"resolved-cpu\",\"bind_translation_error_m\":{:.8},\"bind_linear_error\":{:.8},\"probes\":[{}]}}",
        bind_t,
        bind_l,
        probes_json.join(",")
    );

    // LBS reference: bind identity and posed displacement.
    let bind_mats = skin_matrices(&rest_worlds, &fixture.skin_map).expect("rest skin matrices");
    let bind_out = skin_baked_mesh(
        &fixture.skin.bind,
        &fixture.skin.joints,
        &fixture.skin.weights,
        &bind_mats,
    )
    .expect("bind skinning");
    let mut bind_err = 0.0_f32;
    for (a, b) in bind_out
        .positions
        .iter()
        .zip(fixture.skin.bind.positions.iter())
    {
        bind_err = bind_err.max((a[0] - b[0]).abs());
        bind_err = bind_err.max((a[1] - b[1]).abs());
        bind_err = bind_err.max((a[2] - b[2]).abs());
    }
    let posed = fixture.skin.posed_baked().expect("posed skinning");
    let mut posed_max = 0.0_f32;
    let mut posed_sum = 0.0_f64;
    for (a, b) in posed
        .positions
        .iter()
        .zip(fixture.skin.bind.positions.iter())
    {
        let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        posed_max = posed_max.max(d);
        posed_sum += f64::from(d);
    }
    let posed_mean = posed_sum / posed.positions.len().max(1) as f64;
    println!(
        "{{\"row\":\"skin_lbs\",\"mode\":\"resolved-cpu\",\"bind_identity_max_error_m\":{:.8},\"posed_max_displacement_m\":{:.4},\"posed_mean_displacement_m\":{:.4}}}",
        bind_err, posed_max, posed_mean
    );

    let gate_ok = probes.iter().all(|p| match (&p.result, p.expected_kind) {
        (Ok(_), None) => true,
        (Err(e), Some(kind)) => e.kind == kind,
        _ => false,
    });
    let pass = gate_ok
        && bind_err < 1.0e-4
        && posed_max > 0.05
        && hero.isolated_px > 0
        && fixture.track_fk_max_diff < 1.0e-4
        && fk_parts_max_diff == 0.0
        && track_parts_max_diff < 1.0e-4;
    println!(
        "{{\"row\":\"summary\",\"mode\":\"resolved-cpu\",\"status\":\"{}\",\"gate_ok\":{},\"track_fk_tolerance\":0.0001,\"bind_identity_tolerance_m\":0.0001}}",
        if pass { "pass" } else { "fail" },
        gate_ok
    );
    if pass { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saiakera::motion::bake::SampledBody;

    fn fixture() -> Fixture {
        build_fixture().expect("fixture builds")
    }

    #[test]
    fn fk_parts_carry_resolved_worlds_verbatim() {
        let f = fixture();
        assert_eq!(f.scene.parts.len(), 4);
        // Bones first, then the rigid attachment, then pier.
        let expected: [(&str, &str, &str); 4] = [
            ("hero", "torso", "bone"),
            ("hero", "arm", "bone"),
            ("hero", "tool", "attachment"),
            ("pier", "pier", "resolved_instance"),
        ];
        for (part, (actor, name, kind)) in f.scene.parts.iter().zip(expected) {
            assert_eq!(part.actor, actor, "{part:?}");
            assert_eq!(part.part, name, "{part:?}");
            assert_eq!(part.source_kind, kind, "{part:?}");
        }
        assert_eq!(
            f.scene
                .parts
                .iter()
                .map(|p| p.render_id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        // Attachment world = torso bone world composed with
        // its fixed local offset: at the swing pose the
        // torso does not rotate, so the tool sits at
        // torso origin + (0, 1, 0) exactly.
        let tool = &f.scene.parts[2];
        assert!((tool.world.translation[0] - 0.0).abs() < 1e-6, "{tool:?}");
        assert!((tool.world.translation[1] - 2.6).abs() < 1e-6, "{tool:?}");
        assert!((tool.world.translation[2] + 2.0).abs() < 1e-6, "{tool:?}");
        // Bone worlds equal the FK output affines verbatim.
        for part in &f.scene.parts[..2] {
            let bw = f.fk_world.bone(&part.source_id).expect("fk bone");
            assert_eq!(part.world, AffineSpec::from_core(&bw.world));
        }
        f.scene.validate().expect("scene validates");
    }

    #[test]
    fn converted_parts_are_snapshots_later_fk_cannot_move() {
        // The no-stepping guarantee by construction: the
        // converter copies affines out of a finished
        // RigWorld; re-evaluating FK with another pose
        // cannot reach back into converted parts.
        let f = fixture();
        let before: Vec<AffineSpec> = f.scene.parts.iter().map(|p| p.world).collect();
        let mut other = Pose::default();
        other.values.insert(
            JointId::new("j-arm"),
            JointValue::Angle(Radian::from_degrees(40.0)),
        );
        let other_world = f
            .rig
            .evaluate_on(&f.assembly, &other)
            .expect("other pose evaluates");
        // The other pose really is a different resolution...
        let other_arm = AffineSpec::from_core(&other_world.bone("arm").expect("arm").world);
        assert!(
            affine_max_diff(&other_arm, &before[1]) > 0.1,
            "poses must resolve differently"
        );
        // ...yet the converted scene is untouched.
        let after: Vec<AffineSpec> = f.scene.parts.iter().map(|p| p.world).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn track_frame_parts_match_fk_and_unknown_body_rejects() {
        let f = fixture();
        assert!(
            f.track_fk_max_diff < 1.0e-4,
            "track/FK diff {} exceeds the cross-source tolerance",
            f.track_fk_max_diff
        );
        let identity = identity_from_rig(&f.rig, Some(&f.assembly));
        assert_eq!(identity.len(), 3, "torso, arm, tool: {identity:?}");
        let from_track = ResolvedScene::from_track_frame(
            &f.track_frame,
            &identity,
            &f.meshes,
            &BTreeMap::new(),
            [0.8, 0.8, 0.8, 1.0],
        )
        .expect("track converts");
        assert_eq!(from_track.parts.len(), 3);
        // Track parts (bones + attachment) agree with the
        // FK parts of the same pose within the tolerance.
        for (track_part, fk_part) in from_track.parts.iter().zip(f.scene.parts.iter()) {
            assert_eq!(track_part.actor, fk_part.actor);
            assert_eq!(track_part.part, fk_part.part);
            assert!(
                affine_max_diff(&track_part.world, &fk_part.world) < 1.0e-4,
                "{} vs {}",
                track_part.source_id,
                fk_part.source_id
            );
        }
        // A frame body without declared identity rejects;
        // it is never dropped or defaulted.
        let mut rogue = f.track_frame.clone();
        rogue.bodies.push(SampledBody {
            body: saiakera::motion::bake::BodyIdText::new("ghost"),
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            linear_velocity: [0.0, 0.0, 0.0],
            angular_velocity: [0.0, 0.0, 0.0],
        });
        let err = ResolvedScene::from_track_frame(
            &rogue,
            &identity,
            &f.meshes,
            &BTreeMap::new(),
            [0.8, 0.8, 0.8, 1.0],
        )
        .unwrap_err();
        assert_eq!(err.kind, "unknown_body");
    }

    #[test]
    fn cpu_rasterizer_frontmost_wins_and_actors_occlude() {
        let f = fixture();
        let camera = CpuCamera::from_resolved(&f.camera);
        let full = cpu_render_scene(&f.scene, &camera, None).expect("full render");
        assert_eq!(full.len(), (W * H) as usize);
        // Every hero part renders in the isolated pass; in
        // the full pass the pier (between camera and hero)
        // may cover a whole small part (the tool), so the
        // full-pass guarantee is per-actor, not per-part.
        let hero_iso = cpu_render_scene(&f.scene, &camera, Some("hero")).expect("hero iso");
        for part in f.scene.parts.iter().filter(|p| p.actor == "hero") {
            assert!(
                count_id(&hero_iso, part.render_id) > 0,
                "hero part {} invisible in isolation",
                part.part
            );
        }
        assert!(count_id(&full, 4) > 0, "pier must be visible");
        // The pier stands between camera and hero: it must
        // cover some hero pixels (visible < isolated).
        let map = ActorMap::from_scene(&f.scene);
        let hero = actor_counts(
            &map.collapse(&hero_iso),
            &map.collapse(&full),
            &map,
            "hero",
            3,
        );
        assert!(hero.isolated_px > 0);
        assert!(
            hero.visible_px < hero.isolated_px,
            "pier should occlude hero: {hero:?}"
        );
        assert_eq!(hero.parts, 3);
    }

    #[test]
    fn actor_mask_union_counts_overlapping_parts_once() {
        // Synthetic buffers: parts 1 and 2 (same actor)
        // overlap; the union counts shared pixels once,
        // exactly like measure_group.
        let mut scene_parts: Vec<PartSpec> = Vec::new();
        let f = fixture();
        for (i, part) in f.scene.parts.iter().take(2).enumerate() {
            let mut p = part.clone();
            p.render_id = (i + 1) as u32;
            scene_parts.push(p);
        }
        let scene = ResolvedScene::new(scene_parts);
        let map = ActorMap::from_scene(&scene);
        let hero_id = map.actor_render_id("hero").expect("hero");
        // Part buffers: px0 both isolated-overlap, px1 part1
        // only, px2 part2 only, px3 background.
        let iso_parts = [1u32, 1, 2, 0];
        let full_parts = [1u32, 1, 2, 0];
        let counts = actor_counts(
            &map.collapse(&iso_parts),
            &map.collapse(&full_parts),
            &map,
            "hero",
            2,
        );
        assert_eq!(counts.isolated_px, 3, "union of 4 part px with 1 overlap");
        assert_eq!(map.collapse(&iso_parts)[0], hero_id);
        assert_eq!(map.collapse(&full_parts)[3], 0);
        let _ = scene;
    }

    #[test]
    fn cpu_proxy_agrees_with_core_measure_at_rest() {
        // AC3 anchor: at the SAI-070 rest pose the proxy's
        // union counts track the core oracle's measure for
        // the same scene and camera (edge rasterization
        // differs; counts must stay within a small bound).
        let f = fixture();
        let camera = CpuCamera::from_resolved(&f.camera);
        let resolved = saiakera::modules::resolve(&f.assembly);
        let rest_scene = ResolvedScene::from_core_resolved(
            &resolved,
            &f.meshes,
            &BTreeMap::new(),
            [0.8, 0.8, 0.8, 1.0],
        )
        .expect("rest scene");
        let full = cpu_render_scene(&rest_scene, &camera, None).expect("rest full");
        let iso = cpu_render_scene(&rest_scene, &camera, Some("hero")).expect("rest iso");
        let map = ActorMap::from_scene(&rest_scene);
        let proxy = actor_counts(&map.collapse(&iso), &map.collapse(&full), &map, "hero", 3);
        let core = saiakera::modules::transforms::measure_actor(&resolved, &f.camera, "hero");
        let tol_iso = ((core.isolated_px as f64) * 0.03).max(20.0) as i64;
        let tol_vis = ((core.visible_px as f64) * 0.03).max(20.0) as i64;
        assert!(
            (proxy.isolated_px as i64 - core.isolated_px as i64).abs() <= tol_iso,
            "iso proxy {} vs core {} (tol {tol_iso})",
            proxy.isolated_px,
            core.isolated_px
        );
        assert!(
            (proxy.visible_px as i64 - core.visible_px as i64).abs() <= tol_vis,
            "vis proxy {} vs core {} (tol {tol_vis})",
            proxy.visible_px,
            core.visible_px
        );
    }

    #[test]
    fn skin_gate_accepts_compatible_and_rejects_each_mutation() {
        let f = fixture();
        for probe in skin_gate_probes(&f) {
            match (probe.result, probe.expected_kind) {
                (Ok(_), None) => {}
                (Err(e), Some(kind)) => assert_eq!(e.kind, kind, "probe {}", probe.name),
                (Ok(_), Some(kind)) => {
                    panic!(
                        "probe {} unexpectedly accepted (expected {kind})",
                        probe.name
                    )
                }
                (Err(e), None) => {
                    panic!("probe {} unexpectedly rejected: {:?}", probe.name, e.kind)
                }
            }
        }
        // Bind error of the compatible skin is ~zero.
        let rest: Vec<AffineSpec> = f
            .rig
            .bones
            .iter()
            .map(|b| {
                AffineSpec::from_core(
                    &f.rig
                        .evaluate_on(&f.assembly, &Pose::default())
                        .expect("rest")
                        .bone(b.id.as_str())
                        .expect("bone")
                        .world,
                )
            })
            .collect();
        let (dt, dl) = bind_pose_max_error(&f.glb_skin, &rest);
        assert!(dt < 1.0e-6, "bind translation error {dt}");
        assert!(dl < 1.0e-6, "bind linear error {dl}");
    }

    #[test]
    fn lbs_bind_pose_is_identity_and_pose_moves_only_driven_side() {
        let f = fixture();
        let rest: Vec<AffineSpec> = f
            .rig
            .bones
            .iter()
            .map(|b| {
                AffineSpec::from_core(
                    &f.rig
                        .evaluate_on(&f.assembly, &Pose::default())
                        .expect("rest")
                        .bone(b.id.as_str())
                        .expect("bone")
                        .world,
                )
            })
            .collect();
        let bind_mats = skin_matrices(&rest, &f.skin_map).expect("bind matrices");
        let bind_out = skin_baked_mesh(&f.skin.bind, &f.skin.joints, &f.skin.weights, &bind_mats)
            .expect("bind skinning");
        for (a, b) in bind_out.positions.iter().zip(f.skin.bind.positions.iter()) {
            for k in 0..3 {
                assert!(
                    (a[k] - b[k]).abs() < 1.0e-4,
                    "bind must be identity: {a:?} vs {b:?}"
                );
            }
        }
        // Posed: elbow-out vertices (bind x > 1.8) swing far;
        // torso-root vertices (bind x < 0.2) stay put because
        // the torso joint world does not move in this pose.
        let posed = f.skin.posed_baked().expect("posed skinning");
        let mut far_max = 0.0_f32;
        let mut root_max = 0.0_f32;
        for (bind_p, posed_p) in f.skin.bind.positions.iter().zip(posed.positions.iter()) {
            let d = ((posed_p[0] - bind_p[0]).powi(2)
                + (posed_p[1] - bind_p[1]).powi(2)
                + (posed_p[2] - bind_p[2]).powi(2))
            .sqrt();
            if bind_p[0] > 1.8 {
                far_max = far_max.max(d);
            } else if bind_p[0] < 0.2 {
                root_max = root_max.max(d);
            }
        }
        assert!(far_max > 0.2, "driven side must move: {far_max}");
        assert!(root_max < 1.0e-4, "root side must stay: {root_max}");
    }

    #[test]
    fn skin_vertex_validation_rejects_bad_rows() {
        let ok_j = [[0u16, 1, 0, 0]];
        let ok_w = [[0.5f32, 0.5, 0.0, 0.0]];
        validate_skinned_vertices(&ok_j, &ok_w, 2).expect("valid rows");
        let bad_joint = [[0u16, 7, 0, 0]];
        assert_eq!(
            validate_skinned_vertices(&bad_joint, &ok_w, 2)
                .unwrap_err()
                .kind,
            "skin_vertex_joint_out_of_range"
        );
        let negative = [[1.5f32, -0.5, 0.0, 0.0]];
        assert_eq!(
            validate_skinned_vertices(&ok_j, &negative, 2)
                .unwrap_err()
                .kind,
            "skin_vertex_weights_invalid"
        );
        let zero = [[0.0f32, 0.0, 0.0, 0.0]];
        assert_eq!(
            validate_skinned_vertices(&ok_j, &zero, 2).unwrap_err().kind,
            "skin_vertex_weights_invalid"
        );
    }

    #[test]
    fn buffer_comparison_metrics_are_exact_on_synthetic_data() {
        let cpu = [0u32, 1, 1, 2, 0];
        let gpu = [0u32, 1, 2, 2, 9];
        let parity = compare_id_buffers(&cpu, &gpu, &[1, 2]);
        assert_eq!(parity.agreement.agree_px, 3);
        assert_eq!(parity.agreement.disagree_px, 2);
        assert_eq!(parity.agreement.total_px, 5);
        assert_eq!(parity.per_part[&1], (2, 1));
        assert_eq!(parity.per_part[&2], (1, 2));
        assert_eq!(parity.gpu_unknown_px, 1);
        assert_eq!(parity.cpu_unknown_px, 0);
        assert!((parity.agreement.ratio() - 0.6).abs() < 1e-12);
    }

    #[test]
    fn mat4_inverse_roundtrips_rigid_affines() {
        let f = fixture();
        let arm = f.skin.joint_worlds[1];
        let m = mat4_from_affine(&arm);
        let inv = mat4_inverse(&m).expect("rigid invertible");
        let prod = mat4_mul(&m, &inv);
        for c in 0..4 {
            for r in 0..4 {
                assert!(
                    (prod[c][r] - MAT4_IDENTITY[c][r]).abs() < 1.0e-5,
                    "M*Minv[{c}][{r}] = {}",
                    prod[c][r]
                );
            }
        }
        // The rigid inverse matches the general inverse.
        let rigid_inv = inverse_rigid_affine(&arm).expect("rigid inverse");
        let rigid_mat = mat4_from_affine(&rigid_inv);
        for c in 0..4 {
            for r in 0..4 {
                assert!((rigid_mat[c][r] - inv[c][r]).abs() < 1.0e-5);
            }
        }
        assert!(mat4_inverse(&[[0.0; 4]; 4]).is_none());
    }
}
