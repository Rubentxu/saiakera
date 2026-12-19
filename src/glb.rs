//! Local import of a single self-contained GLB (SAI-026) with articulated
//! pose extension (SAI-027).
//!
//! Closed scope of the commission: a single binary `.glb`, with its buffers
//! embedded in the BIN chunk, several opaque primitives in triangles and base
//! anchoring. SAI-027 adds skins with joints and ONE sampled clip at a time
//! ([`GlbGeometry::pose_at`]): explicit interpolation subset `LINEAR` and `STEP`
//! over `translation`/`rotation`/`scale` paths; `CUBICSPLINE`, the `weights` path
//! (morph targets) and non-`F32` rotations are stored as unsupported channels and
//! only fail when sampling THAT clip, never certifying the rest pose as the instant pose.
//! Out of scope, with located error: any external resource (buffer or image with `uri`,
//! including another `.gltf`), non-opaque or non-triangular primitives, morphing over
//! skinned primitives and any exceeded budget (geometry or clip). Nothing is ever
//! downloaded: the only input is a local file read by the caller or bytes already in memory.
//!
//! SAI-081 adds, behind the off-by-default `glb-interop` feature and with
//! no new dependency, the optional complement: canonical import into
//! SAI-069 meshes (`import_canonical`), deterministic export of canonical
//! and resolved procedural parts with a digest manifest
//! (`export_glb_parts`/`export_resolved_asset`), traversal-safe local
//! loading under a pack base (`load_glb_under`) and per-file
//! license/digest pack provenance (`validate_pack`/`verify_pack_bytes`).
//! WYRIWYG limits: export is static and opaque only (no skinning,
//! animation or morphs are emitted); geometry round-trips exactly
//! (binary f32/u32) while placements round-trip up to f32 rounding;
//! sheared or mirrored placements are refused instead of approximated.
//!
//! The budget applies in two stages, before measuring: first a pass over the GLB header
//! and the declared JSON (primitive, vertex and triangle counts, external references) and
//! then, with the document parsed, a check of what was actually read. A rejected resource
//! produces no partial geometry: the function returns `Err` and no result.
//!
//! Units: glTF declares meters and Y axis up, like Saiakera's world ([`crate::scene`]); there
//! is no axis nor unit conversion between resource and subject.
//! unidades entre el recurso y el sujeto.

use glam::{Mat4, Quat, Vec3};
use serde_json::Value;
use std::fmt;

/// Geometry budget of an imported resource. Checked over what the JSON declares before
/// reading positions (see the module).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlbBudget {
    /// Primitives (mesh/primitive) at most in the whole resource.
    pub max_primitives: usize,
    /// POSITION vertices summed over all primitives.
    pub max_vertices: usize,
    /// Triangles (indices/3, or vertices/3 if no indices).
    pub max_triangles: usize,
    /// Size of the GLB file in bytes.
    pub max_bytes: usize,
    /// Animation channels summed over all clips (SAI-027).
    pub max_animation_channels: usize,
    /// Keyframes summed: per channel, the `count` of its sampler's input accessor (times)
    /// (SAI-027). A huge clip is rejected over what is declared, before reading any value.
    pub max_animation_keys: usize,
}

impl Default for GlbBudget {
    fn default() -> Self {
        Self {
            max_primitives: 64,
            max_vertices: 200_000,
            max_triangles: 200_000,
            max_bytes: 64 * 1024 * 1024,
            max_animation_channels: 512,
            max_animation_keys: 100_000,
        }
    }
}

/// Stable code of an import rejection.
pub const GLB_CORRUPT: &str = "glb_corrupt";
/// The resource references something external (buffer/image with `uri`).
pub const GLB_EXTERNAL: &str = "glb_external_resource";
/// The declared or read geometry budget was exceeded.
pub const GLB_OVER_BUDGET: &str = "glb_over_budget";
/// Geometry valid as GLB but outside the rigid/opaque scope.
pub const GLB_UNSUPPORTED: &str = "glb_unsupported";
/// The local file could not be read.
pub const GLB_IO: &str = "glb_io";
/// The subject declaration is not valid.
pub const SUBJECT_INVALID: &str = "subject_invalid";

/// Located import error: names the subject and the cause. It never accompanies a partial
/// output: whoever receives it has no approved measure of the subject.
#[derive(Clone, Debug)]
pub struct GlbError {
    /// Identifier of the subject whose resource was rejected.
    pub subject: String,
    /// Stable code of the rejection.
    pub code: &'static str,
    /// Readable cause, without interpreting the message.
    pub message: String,
}

impl GlbError {
    /// Builds the rejection for `subject` with `code` and `message`.
    pub fn new(subject: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for GlbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.subject.is_empty() {
            write!(f, "{}: {}", self.code, self.message)
        } else {
            write!(
                f,
                "{}: sujeto {}: {}",
                self.code, self.subject, self.message
            )
        }
    }
}
impl std::error::Error for GlbError {}

/// Identification of the used resource: declared path and content hash. Two files with the
/// same name and different bytes have different hashes (AC2), so the measure depends on content,
/// not on the name.
/// no del nombre.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ResourceRef {
    /// Local path declared in the script (identification only).
    pub path: String,
    /// blake3 hex of the file's exact bytes.
    pub hash: String,
    /// Size of the file in bytes.
    pub bytes: usize,
}

/// blake3 hex hash of some bytes: the same one the rest of the product uses for revisions and caches.
pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// An opaque primitive of the resource, already in resource space (node and parent transformation applied).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimitiveInfo {
    /// Minimum corner of the primitive's bounding box, in meters.
    pub min: Vec3,
    /// Maximum corner of the same box, in meters.
    pub max: Vec3,
    /// POSITION vertices read.
    pub vertices: usize,
    /// Triangles of the primitive.
    pub triangles: usize,
}

/// Rest local transformation of a node: decomposed TRS or matrix as is. A channel pointing at a
/// `Matrix` node cannot be sampled (there is no TRS to overwrite) and fails when sampling.
/// muestrear (no hay TRS que sobrescribir) y falla al muestrear.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LocalRest {
    Trs {
        translation: Vec3,
        rotation: Quat,
        scale: Vec3,
    },
    Matrix(Mat4),
}

/// Resource node with its hierarchy parent and its rest local transformation (SAI-027): what pose
/// sampling overwrites per channel and composes toward the root with no state between calls.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NodeRest {
    parent: Option<usize>,
    local: LocalRest,
}

/// Read and validated skin (SAI-027): joints as node indices in the order of the `joints` list (the one
/// `JOINTS_0` indexes) and bind inverses per joint; with no inverse accessor, identity, as glTF mandates.
#[derive(Clone, Debug, PartialEq)]
struct SkinData {
    joints: Vec<usize>,
    inverse_bind: Vec<Mat4>,
}

/// Destination path of an animation channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelPath {
    Translation,
    Rotation,
    Scale,
    /// Morph targets: declared path but outside the subset.
    Weights,
}

impl ChannelPath {
    fn name(self) -> &'static str {
        match self {
            ChannelPath::Translation => "translation",
            ChannelPath::Rotation => "rotation",
            ChannelPath::Scale => "scale",
            ChannelPath::Weights => "weights",
        }
    }
}

/// Interpolation of a sampler: only `Linear` and `Step` are sampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelInterp {
    Linear,
    Step,
    CubicSpline,
}

impl ChannelInterp {
    fn name(self) -> &'static str {
        match self {
            ChannelInterp::Linear => "LINEAR",
            ChannelInterp::Step => "STEP",
            ChannelInterp::CubicSpline => "CUBICSPLINE",
        }
    }
}

/// Value of an already read keyframe: vector for translation/scale, raw quaternion `[x, y, z, w]` for
/// rotation (normalized when sampling).
/// muestrear).
#[derive(Clone, Copy, Debug, PartialEq)]
enum ChannelValue {
    Vector(Vec3),
    Rotation([f32; 4]),
}

/// Read channel of a clip (SAI-027). Structurally unreadable is rejected on load; declaredly unsupported
/// (path `weights`, `CUBICSPLINE`, non-`F32` rotation) stays in `unsupported` and only fails when sampling
/// that clip: the rest measure stays honest and no instant is certified by mistake.
#[derive(Clone, Debug, PartialEq)]
struct ChannelData {
    node: usize,
    path: ChannelPath,
    interpolation: ChannelInterp,
    times: Vec<f32>,
    values: Vec<ChannelValue>,
    unsupported: Option<String>,
}

/// Animation clip: channels in declared order.
#[derive(Clone, Debug, PartialEq)]
struct ClipData {
    channels: Vec<ChannelData>,
}

/// Bound vertices of a primitive (SAI-027): positions in mesh space, mesh node and skin if any. In rigid ones
/// the joint/weight lists stay empty.
#[derive(Clone, Debug, PartialEq)]
struct PrimitiveData {
    mesh_node: usize,
    skin: Option<usize>,
    /// Deterministic label: mesh name, else node name, else `primitive-<ordinal>` (SAI-081).
    label: String,
    positions: Vec<Vec3>,
    /// Declared normals, when the primitive carries them (SAI-081); empty otherwise.
    normals: Vec<Vec3>,
    /// Triangle indices (sequential when the primitive declares none) (SAI-081).
    indices: Vec<u32>,
    joints: Vec<[usize; 4]>,
    weights: Vec<[f32; 4]>,
}

/// Pure pose sample at an instant (SAI-027): posed envelopes, joint positions in resource world, posed positions
/// of all vertices (in primitives order) and hash of the posed content. Stateless: two calls with the same clip
/// and instant return bit-for-bit identical values in any query order.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseSample {
    /// Sampled clip; `None` is the rest pose (only instant 0).
    pub clip: Option<usize>,
    /// Requested instant in seconds (the call's, unclamped).
    pub time: f32,
    /// Joint posed envelope, in resource meters.
    pub min: Vec3,
    /// Maximum corner of the same envelope.
    pub max: Vec3,
    /// Posed envelopes per primitive, in read order.
    pub primitives: Vec<PrimitiveInfo>,
    /// Total vertices: the same as at rest.
    pub vertices: usize,
    /// Total triangles: the same as at rest.
    pub triangles: usize,
    /// Per skin, world position of each joint (its node's origin) in the order of the `joints` list.
    pub joint_positions: Vec<Vec<Vec3>>,
    /// Posed positions of all vertices, concatenated in primitives order: a limb-end marker is the posed position
    /// of the bound vertex designating it.
    pub vertex_positions: Vec<Vec3>,
    /// blake3 hash of the posed content: full resource, clip, instant bits, joint matrices and envelopes.
    /// Different clip or different instant, different hash.
    /// Distinto clip o distinto instante, distinta huella.
    pub content_hash: String,
}

/// Native geometry of an accepted self-contained GLB: all its primitives measured as a single set, in resource meters.
/// At rest: with skin, bound positions in bind pose (joints at their declared transformation).
#[derive(Clone, Debug, PartialEq)]
pub struct GlbGeometry {
    /// Identified resource (path + content hash).
    pub resource: ResourceRef,
    /// Minimum corner of the joint envelope, in meters.
    pub min: Vec3,
    /// Maximum corner of the joint envelope, in meters.
    pub max: Vec3,
    /// Opaque primitives of the resource, in read order.
    pub primitives: Vec<PrimitiveInfo>,
    /// Total POSITION vertices read.
    pub vertices: usize,
    /// Total triangles read.
    pub triangles: usize,
    /// Subject later pose errors are attributed to.
    subject: String,
    /// Full hierarchy of the document (parent and rest per node).
    nodes: Vec<NodeRest>,
    /// Skins in declared order.
    skins: Vec<SkinData>,
    /// Clips in declared order.
    animations: Vec<ClipData>,
    /// Bound vertices, parallel to `primitives`.
    primitive_data: Vec<PrimitiveData>,
}

impl GlbGeometry {
    /// Size of the joint envelope per axis, in meters.
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// Short identification of the resource for pose messages.
    fn resource_label(&self) -> String {
        format!(
            "recurso {} (hash {})",
            self.resource.path,
            &self.resource.hash[..12]
        )
    }

    /// Samples the resource pose at an instant (SAI-027).
    ///
    /// Pure and memoryless between calls: skipping, rewinding or playing to the same instant returns the same sample
    /// bit by bit. `clip: None` is rest and only certifies `t == 0`: asking for `t > 0` with no clip is an error, never
    /// the rest pose disguised as the instant pose. With a clip, instants outside each channel's range clamp to the
    /// first/last keyframe (glTF behavior) and each unsupported channel of THAT clip (`weights` path, `CUBICSPLINE`,
    /// non-`F32` rotation, duplicated channel, animated `Matrix` node) is an error naming the resource and the exact channel.
    /// recurso y al canal exacto.
    pub fn pose_at(&self, clip: Option<usize>, time: f32) -> Result<PoseSample, GlbError> {
        let unsupported = |m: String| GlbError::new(&self.subject, GLB_UNSUPPORTED, m);
        let corrupt = |m: String| GlbError::new(&self.subject, GLB_CORRUPT, m);
        if !time.is_finite() {
            return Err(corrupt(format!(
                "{}: instante de pose no finito ({time})",
                self.resource_label()
            )));
        }
        let mut overrides: std::collections::HashMap<usize, TrsOverride> =
            std::collections::HashMap::new();
        match clip {
            None => {
                if time != 0.0 {
                    return Err(unsupported(format!(
                        "{}: with no clip only the rest pose at t=0 is certified; instant {time} requires a clip",
                        self.resource_label()
                    )));
                }
            }
            Some(ci) => {
                let Some(clip_data) = self.animations.get(ci) else {
                    return Err(unsupported(format!(
                        "{}: declares no clip {ci} (has {} clips)",
                        self.resource_label(),
                        self.animations.len()
                    )));
                };
                let mut seen: std::collections::HashSet<(usize, &'static str)> =
                    std::collections::HashSet::new();
                for (hi, channel) in clip_data.channels.iter().enumerate() {
                    let location = format!("animations[{ci}].channels[{hi}]");
                    if channel.path == ChannelPath::Weights {
                        return Err(unsupported(format!(
                            "{}: {location} (node {}) declares the weights path (morph targets); outside the admitted subset (translation/rotation/scale)",
                            self.resource_label(),
                            channel.node
                        )));
                    }
                    if let Some(reason) = &channel.unsupported {
                        return Err(unsupported(format!(
                            "{}: {location} (node {}, path {}): {reason}",
                            self.resource_label(),
                            channel.node,
                            channel.path.name()
                        )));
                    }
                    if channel.interpolation == ChannelInterp::CubicSpline {
                        return Err(unsupported(format!(
                            "{}: {location} (node {}, path {}) declares CUBICSPLINE interpolation; only LINEAR and STEP are admitted",
                            self.resource_label(),
                            channel.node,
                            channel.path.name()
                        )));
                    }
                    if matches!(self.nodes[channel.node].local, LocalRest::Matrix(_)) {
                        return Err(unsupported(format!(
                            "{}: {location} animates node {} (path {}), declared with a matrix instead of TRS; outside the admitted subset",
                            self.resource_label(),
                            channel.node,
                            channel.path.name()
                        )));
                    }
                    if !seen.insert((channel.node, channel.path.name())) {
                        return Err(unsupported(format!(
                            "{}: {location} repeats destination node {} path {}; two channels in the same clip cannot write the same property",
                            self.resource_label(),
                            channel.node,
                            channel.path.name()
                        )));
                    }
                    let value = self.sample_channel(ci, hi, channel, time)?;
                    let slot = overrides.entry(channel.node).or_default();
                    match (channel.path, value) {
                        (ChannelPath::Translation, ChannelValue::Vector(v)) => {
                            slot.translation = Some(v);
                        }
                        (ChannelPath::Scale, ChannelValue::Vector(v)) => {
                            slot.scale = Some(v);
                        }
                        (ChannelPath::Rotation, ChannelValue::Rotation(q)) => {
                            slot.rotation =
                                Some(Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize());
                        }
                        _ => {
                            return Err(corrupt(format!(
                                "{}: {location} produced a value of unexpected type",
                                self.resource_label()
                            )));
                        }
                    }
                }
            }
        }
        let worlds = compute_worlds(&self.subject, &self.nodes, &overrides)?;
        let skins_mats = skin_matrices(&self.skins, &worlds);
        let joint_positions: Vec<Vec<Vec3>> = self
            .skins
            .iter()
            .map(|skin| {
                skin.joints
                    .iter()
                    .map(|&joint| worlds[joint].transform_point3(Vec3::ZERO))
                    .collect()
            })
            .collect();
        let mut vertex_positions: Vec<Vec3> =
            Vec::with_capacity(self.primitive_data.iter().map(|p| p.positions.len()).sum());
        let mut primitives = Vec::with_capacity(self.primitive_data.len());
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (data, rest) in self.primitive_data.iter().zip(&self.primitives) {
            let posed = posed_positions(data, &worlds, &skins_mats);
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for p in &posed {
                if !p.is_finite() {
                    return Err(corrupt(format!(
                        "{}: non-finite posed position when sampling the pose",
                        self.resource_label()
                    )));
                }
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            min = min.min(lo);
            max = max.max(hi);
            vertex_positions.extend(posed);
            primitives.push(PrimitiveInfo {
                min: lo,
                max: hi,
                vertices: rest.vertices,
                triangles: rest.triangles,
            });
        }
        // Hash of the posed content: full resource (the hash already covers the clip byte by byte), clip, instant bits,
        // joint matrices and posed envelopes.
        let mut hasher = blake3::Hasher::new();
        let mut push = |bytes: &[u8]| {
            hasher.update(bytes);
            hasher.update(b"\n");
        };
        push(b"sai027:posed-pose:v1");
        push(self.resource.hash.as_bytes());
        push(format!("clip:{clip:?}").as_bytes());
        push(&time.to_bits().to_le_bytes());
        for mats in &skins_mats {
            for mat in mats {
                for v in mat.to_cols_array() {
                    push(&v.to_bits().to_le_bytes());
                }
            }
        }
        for p in &primitives {
            for v in p.min.to_array().into_iter().chain(p.max.to_array()) {
                push(&v.to_bits().to_le_bytes());
            }
        }
        Ok(PoseSample {
            clip,
            time,
            min,
            max,
            primitives,
            vertices: self.vertices,
            triangles: self.triangles,
            joint_positions,
            vertex_positions,
            content_hash: hasher.finalize().to_hex().to_string(),
        })
    }

    /// Value of a channel at an instant: clamping at the ends, `STEP` keeps the previous keyframe and `LINEAR` interpolates
    /// (lerp in TRS, short slerp in rotation).
    fn sample_channel(
        &self,
        clip_index: usize,
        channel_index: usize,
        channel: &ChannelData,
        time: f32,
    ) -> Result<ChannelValue, GlbError> {
        let corrupt = |m: String| GlbError::new(&self.subject, GLB_CORRUPT, m);
        let location = format!("animations[{clip_index}].channels[{channel_index}]");
        let times = &channel.times;
        let values = &channel.values;
        let at = |i: usize| -> Result<ChannelValue, GlbError> {
            match values[i] {
                ChannelValue::Vector(v) => Ok(ChannelValue::Vector(v)),
                ChannelValue::Rotation(q) => {
                    let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
                    if quat.length() < 1e-6 || !quat.is_finite() {
                        return Err(corrupt(format!(
                            "{}: {location} keyframe {i} with degenerate rotation",
                            self.resource_label()
                        )));
                    }
                    Ok(ChannelValue::Rotation(quat.normalize().to_array()))
                }
            }
        };
        if time <= times[0] {
            return at(0);
        }
        if time >= *times.last().unwrap() {
            return at(values.len() - 1);
        }
        let next = times.partition_point(|t| *t <= time);
        let i = next - 1;
        if channel.interpolation == ChannelInterp::Step {
            return at(i);
        }
        let span = times[i + 1] - times[i];
        let u = if span > 0.0 {
            (time - times[i]) / span
        } else {
            0.0
        };
        match (values[i], values[i + 1]) {
            (ChannelValue::Vector(a), ChannelValue::Vector(b)) => {
                Ok(ChannelValue::Vector(a.lerp(b, u)))
            }
            (ChannelValue::Rotation(a), ChannelValue::Rotation(b)) => {
                let qa = Quat::from_xyzw(a[0], a[1], a[2], a[3]).normalize();
                let qb = Quat::from_xyzw(b[0], b[1], b[2], b[3]).normalize();
                Ok(ChannelValue::Rotation(slerp(qa, qb, u).to_array()))
            }
            _ => Err(corrupt(format!(
                "{}: {location} mixes value types across keyframes",
                self.resource_label()
            ))),
        }
    }
}

/// Counts declared in the JSON, before reading any position.
struct Declared {
    primitives: usize,
    vertices: usize,
    triangles: usize,
    animation_channels: usize,
    animation_keys: usize,
}

fn over(subject: &str, what: &str, have: usize, max: usize) -> GlbError {
    GlbError::new(
        subject,
        GLB_OVER_BUDGET,
        format!("{what} declared {have} exceed the budget of {max}"),
    )
}

/// Extracts and validates the JSON declaring the resource, without touching the BIN.
///
/// Rejects the external and the over-budget using only what is declared: it is the first barrier, prior to any measurement.
fn preflight(subject: &str, bytes: &[u8], budget: &GlbBudget) -> Result<Value, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    if bytes.len() > budget.max_bytes {
        return Err(over(
            subject,
            "bytes del GLB",
            bytes.len(),
            budget.max_bytes,
        ));
    }
    if bytes.len() < 12 || &bytes[0..4] != b"glTF" {
        return Err(corrupt(
            "no es un GLB binario (falta la cabecera glTF); los .gltf de texto no se importan"
                .into(),
        ));
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let total = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if version != 2 {
        return Err(corrupt(format!(
            "GLB version {version} unsupported; version 2 required"
        )));
    }
    if total != bytes.len() {
        return Err(corrupt(format!(
            "truncated header or extra bytes: declares {total} and the file has {}",
            bytes.len()
        )));
    }
    // First chunk: must be the JSON.
    if bytes.len() < 20 {
        return Err(corrupt("GLB truncado antes del chunk JSON".into()));
    }
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    if &bytes[16..20] != b"JSON" || 20 + json_len > bytes.len() {
        return Err(corrupt(
            "primer chunk ausente o truncado: no es el JSON".into(),
        ));
    }
    let json: Value = serde_json::from_slice(&bytes[20..20 + json_len])
        .map_err(|e| corrupt(format!("JSON del GLB ilegible: {e}")))?;

    // No external references: buffers and images only embedded.
    if let Some(buffers) = json.get("buffers").and_then(Value::as_array) {
        for (i, buffer) in buffers.iter().enumerate() {
            if let Some(uri) = buffer.get("uri").and_then(Value::as_str) {
                return Err(GlbError::new(
                    subject,
                    GLB_EXTERNAL,
                    format!(
                        "buffers[{i}] references an external resource ({uri}); only the buffer embedded in the BIN is admitted"
                    ),
                ));
            }
        }
    }
    if let Some(images) = json.get("images").and_then(Value::as_array) {
        for (i, image) in images.iter().enumerate() {
            if let Some(uri) = image.get("uri").and_then(Value::as_str) {
                return Err(GlbError::new(
                    subject,
                    GLB_EXTERNAL,
                    format!("images[{i}] referencia un recurso externo ({uri})"),
                ));
            }
        }
    }
    // Materials: opaque only (no alphaMode or alphaMode OPAQUE).
    if let Some(materials) = json.get("materials").and_then(Value::as_array) {
        for (i, material) in materials.iter().enumerate() {
            if let Some(mode) = material.get("alphaMode").and_then(Value::as_str)
                && mode != "OPAQUE"
            {
                return Err(GlbError::new(
                    subject,
                    GLB_UNSUPPORTED,
                    format!(
                        "materials[{i}] declares alphaMode {mode}; only opaque primitives are admitted"
                    ),
                ));
            }
        }
    }
    Ok(json)
}

/// Counts what is declared: primitives, POSITION vertices and triangles.
///
/// Triangles come from the index accessor (`count / 3`) or, with no indices, from positions. A missing or non-integer
/// count is a corrupt GLB, not a silent zero.
/// corrupto, no un cero silencioso.
fn declared_counts(subject: &str, json: &Value) -> Result<Declared, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let accessors = json
        .get("accessors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let count_of = |index: u64| -> Result<usize, GlbError> {
        accessors
            .get(index as usize)
            .and_then(|a| a.get("count"))
            .and_then(Value::as_u64)
            .map(|c| c as usize)
            .ok_or_else(|| corrupt(format!("accessors[{index}].count ausente o no entero")))
    };
    let mut declared = Declared {
        primitives: 0,
        vertices: 0,
        triangles: 0,
        animation_channels: 0,
        animation_keys: 0,
    };
    if let Some(meshes) = json.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            let Some(primitives) = mesh.get("primitives").and_then(Value::as_array) else {
                continue;
            };
            for primitive in primitives {
                declared.primitives += 1;
                if let Some(mode) = primitive.get("mode").and_then(Value::as_u64)
                    && mode != 4
                {
                    return Err(GlbError::new(
                        subject,
                        GLB_UNSUPPORTED,
                        format!("primitive with mode {mode}; only triangles (mode 4) are admitted"),
                    ));
                }
                let Some(positions) = primitive
                    .get("attributes")
                    .and_then(|a| a.get("POSITION"))
                    .and_then(Value::as_u64)
                else {
                    return Err(corrupt(
                        "primitive with no declared POSITION attribute".into(),
                    ));
                };
                let vertices = count_of(positions)?;
                declared.vertices += vertices;
                let triangles = match primitive.get("indices").and_then(Value::as_u64) {
                    Some(indices) => count_of(indices)? / 3,
                    None => vertices / 3,
                };
                declared.triangles += triangles;
            }
        }
    }
    // SAI-027: declared channels and keyframes, from the JSON alone. Keyframes are counted per channel (the `count` of its
    // sampler's times accessor); a channel with no sampler or sampler with no input is corrupt, not a silent zero.
    if let Some(animations) = json.get("animations").and_then(Value::as_array) {
        for animation in animations {
            let samplers = animation
                .get("samplers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(channels) = animation.get("channels").and_then(Value::as_array) {
                for channel in channels {
                    declared.animation_channels += 1;
                    let Some(sampler_index) = channel.get("sampler").and_then(Value::as_u64) else {
                        return Err(corrupt("animation channel with no declared sampler".into()));
                    };
                    let Some(input) = samplers
                        .get(sampler_index as usize)
                        .and_then(|s| s.get("input"))
                        .and_then(Value::as_u64)
                    else {
                        return Err(corrupt(format!(
                            "animation sampler {sampler_index} with no declared input"
                        )));
                    };
                    declared.animation_keys += count_of(input)?;
                }
            }
        }
    }
    Ok(declared)
}

/// Applies the budget to what is declared, before loading the document.
fn check_budget(subject: &str, declared: &Declared, budget: &GlbBudget) -> Result<(), GlbError> {
    if declared.primitives > budget.max_primitives {
        return Err(over(
            subject,
            "primitivas",
            declared.primitives,
            budget.max_primitives,
        ));
    }
    if declared.vertices > budget.max_vertices {
        return Err(over(
            subject,
            "vertices",
            declared.vertices,
            budget.max_vertices,
        ));
    }
    if declared.triangles > budget.max_triangles {
        return Err(over(
            subject,
            "triangles",
            declared.triangles,
            budget.max_triangles,
        ));
    }
    if declared.animation_channels > budget.max_animation_channels {
        return Err(over(
            subject,
            "animation channels",
            declared.animation_channels,
            budget.max_animation_channels,
        ));
    }
    if declared.animation_keys > budget.max_animation_keys {
        return Err(over(
            subject,
            "animation keyframes",
            declared.animation_keys,
            budget.max_animation_keys,
        ));
    }
    Ok(())
}

/// Matrix of the `gltf` crate as glam [`Mat4`] (same conversion the SAI-026 rigid measurement used for node matrices).
fn mat4_from_crate(m: [[f32; 4]; 4]) -> Mat4 {
    let flat: [f32; 16] = std::array::from_fn(|i| m[i / 4][i % 4]);
    Mat4::from_cols_array(&flat)
}

/// Rest local transformation of a document node.
fn local_rest_of(node: &gltf::scene::Node<'_>) -> LocalRest {
    match node.transform() {
        gltf::scene::Transform::Matrix { matrix } => LocalRest::Matrix(mat4_from_crate(matrix)),
        gltf::scene::Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => LocalRest::Trs {
            translation: Vec3::from_array(translation),
            rotation: Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]),
            scale: Vec3::from_array(scale),
        },
    }
}

/// Reads and validates document skins (counts, finite inverses).
fn parse_skins<'s, F>(
    subject: &str,
    document: &gltf::Document,
    get_buffer: &F,
) -> Result<Vec<SkinData>, GlbError>
where
    F: Clone + Fn(gltf::Buffer<'_>) -> Option<&'s [u8]>,
{
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let mut skins = Vec::new();
    for (i, skin) in document.skins().enumerate() {
        let joints: Vec<usize> = skin.joints().map(|n| n.index()).collect();
        if joints.is_empty() {
            return Err(corrupt(format!("skins[{i}] declares no joints")));
        }
        let inverse_bind = match skin.inverse_bind_matrices() {
            None => vec![Mat4::IDENTITY; joints.len()],
            Some(accessor) => {
                let Some(iter) =
                    gltf::accessor::Iter::<[[f32; 4]; 4]>::new(accessor, get_buffer.clone())
                else {
                    return Err(corrupt(format!(
                        "skins[{i}]: inversas de ligadura ilegibles en el buffer embebido"
                    )));
                };
                let mats: Vec<Mat4> = iter
                    .map(|m| {
                        let mat = mat4_from_crate(m);
                        if mat.to_cols_array().iter().all(|v| v.is_finite()) {
                            Ok(mat)
                        } else {
                            Err(corrupt(format!(
                                "skins[{i}]: inversa de ligadura no finita"
                            )))
                        }
                    })
                    .collect::<Result<_, _>>()?;
                if mats.len() != joints.len() {
                    return Err(corrupt(format!(
                        "skins[{i}] declares {} joints but {} bind inverses",
                        joints.len(),
                        mats.len()
                    )));
                }
                mats
            }
        };
        skins.push(SkinData {
            joints,
            inverse_bind,
        });
    }
    Ok(skins)
}

/// Reads document clips: unreadable or incoherent is rejected here; unsupported (path, interpolation, encoding) is stored
/// marked on the channel to fail only when sampling that clip.
fn parse_animations<'s, F>(
    subject: &str,
    document: &gltf::Document,
    get_buffer: &F,
) -> Result<Vec<ClipData>, GlbError>
where
    F: Clone + Fn(gltf::Buffer<'_>) -> Option<&'s [u8]>,
{
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let mut animations = Vec::new();
    for (ci, animation) in document.animations().enumerate() {
        let mut channels = Vec::new();
        for (hi, channel) in animation.channels().enumerate() {
            let location = format!("animations[{ci}].channels[{hi}]");
            let target = channel.target();
            let path = match target.property() {
                gltf::animation::Property::Translation => ChannelPath::Translation,
                gltf::animation::Property::Rotation => ChannelPath::Rotation,
                gltf::animation::Property::Scale => ChannelPath::Scale,
                gltf::animation::Property::MorphTargetWeights => ChannelPath::Weights,
            };
            let sampler = channel.sampler();
            let interpolation = match sampler.interpolation() {
                gltf::animation::Interpolation::Linear => ChannelInterp::Linear,
                gltf::animation::Interpolation::Step => ChannelInterp::Step,
                gltf::animation::Interpolation::CubicSpline => ChannelInterp::CubicSpline,
            };
            let reader = channel.reader(get_buffer.clone());
            let Some(inputs) = reader.read_inputs() else {
                return Err(corrupt(format!(
                    "{location}: unreadable animation times in the embedded buffer"
                )));
            };
            let times: Vec<f32> = inputs.collect();
            if times.is_empty() || times.iter().any(|t| !t.is_finite()) {
                return Err(corrupt(format!(
                    "{location}: empty or non-finite animation times"
                )));
            }
            if times.windows(2).any(|w| w[1] <= w[0]) {
                return Err(corrupt(format!("{location}: times do not grow strictly")));
            }
            let expected = if interpolation == ChannelInterp::CubicSpline {
                times.len() * 3
            } else {
                times.len()
            };
            if sampler.output().count() != expected {
                return Err(corrupt(format!(
                    "{location}: declares {} outputs for {} times with interpolation {}",
                    sampler.output().count(),
                    times.len(),
                    interpolation.name()
                )));
            }
            let mut values = Vec::new();
            let mut unsupported = None;
            match path {
                ChannelPath::Weights => {
                    unsupported = Some(
                        "the weights path (morph targets) is outside the admitted subset"
                            .to_string(),
                    );
                }
                ChannelPath::Translation | ChannelPath::Scale => {
                    let Some(outputs) = reader.read_outputs() else {
                        return Err(corrupt(format!(
                            "{location}: unreadable animation outputs in the embedded buffer"
                        )));
                    };
                    let iter = match outputs {
                        gltf::animation::util::ReadOutputs::Translations(it) => Some(it),
                        gltf::animation::util::ReadOutputs::Scales(it) => Some(it),
                        _ => None,
                    };
                    let Some(iter) = iter else {
                        return Err(corrupt(format!(
                            "{location}: animation outputs of unexpected type"
                        )));
                    };
                    for v in iter {
                        let vec = Vec3::from_array(v);
                        if !vec.is_finite() {
                            return Err(corrupt(format!(
                                "{location}: non-finite animation output"
                            )));
                        }
                        values.push(ChannelValue::Vector(vec));
                    }
                }
                ChannelPath::Rotation => {
                    let Some(outputs) = reader.read_outputs() else {
                        return Err(corrupt(format!(
                            "{location}: unreadable rotations in the embedded buffer"
                        )));
                    };
                    match outputs {
                        gltf::animation::util::ReadOutputs::Rotations(
                            gltf::animation::util::Rotations::F32(it),
                        ) => {
                            for q in it {
                                if !q.iter().all(|v| v.is_finite()) {
                                    return Err(corrupt(format!(
                                        "{location}: non-finite rotation in the resource"
                                    )));
                                }
                                let norm = Quat::from_xyzw(q[0], q[1], q[2], q[3]).length();
                                if norm < 1e-6 {
                                    return Err(corrupt(format!(
                                        "{location}: zero-norm rotation in the resource"
                                    )));
                                }
                                values.push(ChannelValue::Rotation(q));
                            }
                        }
                        _ => {
                            unsupported = Some(
                                "rotations encoded other than F32 are outside the admitted subset"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            if unsupported.is_none() && values.len() != expected {
                return Err(corrupt(format!(
                    "{location}: {} values read for {} times",
                    values.len(),
                    times.len()
                )));
            }
            channels.push(ChannelData {
                node: target.node().index(),
                path,
                interpolation,
                times,
                values,
                unsupported,
            });
        }
        animations.push(ClipData { channels });
    }
    Ok(animations)
}

/// Sampled TRS overwrite of a node at an instant.
#[derive(Clone, Copy, Debug, Default)]
struct TrsOverride {
    translation: Option<Vec3>,
    rotation: Option<Quat>,
    scale: Option<Vec3>,
}

/// Short slerp between two unit rotations (hemisphere: the sign flips if the scalar product is negative). Deterministic and pure.
fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut b = b;
    let mut dot = a.dot(b);
    if dot < 0.0 {
        b = -b;
        dot = -dot;
    }
    if dot > 0.9995 {
        return (a + (b - a) * t).normalize();
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin_theta = theta.sin();
    let wa = (theta * (1.0 - t)).sin() / sin_theta;
    let wb = (theta * t).sin() / sin_theta;
    (a * wa + b * wb).normalize()
}

/// World matrices of all nodes with the instant's overwrites applied over rest. Pure: same overwrite map, same matrices, in any call order.
fn compute_worlds(
    subject: &str,
    nodes: &[NodeRest],
    overrides: &std::collections::HashMap<usize, TrsOverride>,
) -> Result<Vec<Mat4>, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let local_of = |index: usize| -> Mat4 {
        let over = overrides.get(&index);
        match nodes[index].local {
            LocalRest::Matrix(m) => m,
            LocalRest::Trs {
                translation,
                rotation,
                scale,
            } => {
                let t = over.and_then(|o| o.translation).unwrap_or(translation);
                let r = over.and_then(|o| o.rotation).unwrap_or(rotation);
                let s = over.and_then(|o| o.scale).unwrap_or(scale);
                Mat4::from_translation(t) * Mat4::from_quat(r) * Mat4::from_scale(s)
            }
        }
    };
    let mut worlds: Vec<Option<Mat4>> = vec![None; nodes.len()];
    for start in 0..nodes.len() {
        if worlds[start].is_some() {
            continue;
        }
        // Chain of the node to the root, until one already resolved.
        let mut chain: Vec<usize> = Vec::new();
        let mut cursor = Some(start);
        while let Some(index) = cursor {
            if worlds[index].is_some() {
                break;
            }
            chain.push(index);
            if chain.len() > 128 {
                return Err(corrupt("node hierarchy too deep or with a cycle".into()));
            }
            cursor = nodes[index].parent;
        }
        let mut parent_world = cursor
            .and_then(|index| worlds[index])
            .unwrap_or(Mat4::IDENTITY);
        for &index in chain.iter().rev() {
            parent_world *= local_of(index);
            worlds[index] = Some(parent_world);
        }
    }
    Ok(worlds.into_iter().map(Option::unwrap).collect())
}

/// Skin matrices: per skin, `world(joint) * inverse`.
fn skin_matrices(skins: &[SkinData], worlds: &[Mat4]) -> Vec<Vec<Mat4>> {
    skins
        .iter()
        .map(|skin| {
            skin.joints
                .iter()
                .zip(&skin.inverse_bind)
                .map(|(&joint, ibm)| worlds[joint] * *ibm)
                .collect()
        })
        .collect()
}

/// Posed positions of a primitive's vertices given the instant's worlds and skin matrices. Rigid: mesh node world.
/// With skin: linear blend by weights and, afterwards, the mesh node world (identity in usual resources).
fn posed_positions(data: &PrimitiveData, worlds: &[Mat4], skins_mats: &[Vec<Mat4>]) -> Vec<Vec3> {
    let mesh_world = worlds[data.mesh_node];
    match data.skin {
        None => data
            .positions
            .iter()
            .map(|p| mesh_world.transform_point3(*p))
            .collect(),
        Some(skin_index) => {
            let mats = &skins_mats[skin_index];
            data.positions
                .iter()
                .zip(&data.joints)
                .zip(&data.weights)
                .map(|((p, joints), weights)| {
                    let mut acc = Vec3::ZERO;
                    for k in 0..4 {
                        if weights[k] != 0.0 {
                            acc += mats[joints[k]].transform_point3(*p) * weights[k];
                        }
                    }
                    mesh_world.transform_point3(acc)
                })
                .collect()
        }
    }
}

/// Loads and measures a self-contained GLB already in memory.
///
/// `path_label` is the path declared in the script: only stored as identification next to the content hash; never opened.
/// Rejection order (all before returning geometry): header and external references over what is declared, budget over declared
/// counts, parsing with the `gltf` crate (also without the `import` feature, so it never resolves URIs), rigid/opaque acceptability
/// per primitive and, at the end, budget over what was read.
pub fn load_glb_bytes(
    subject: &str,
    path_label: &str,
    bytes: &[u8],
    budget: &GlbBudget,
) -> Result<GlbGeometry, GlbError> {
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    let json = preflight(subject, bytes, budget)?;
    let declared = declared_counts(subject, &json)?;
    check_budget(subject, &declared, budget)?;
    if declared.primitives == 0 {
        return Err(corrupt("el GLB no declara ninguna primitiva".into()));
    }

    let gltf = gltf::Gltf::from_slice(bytes)
        .map_err(|e| corrupt(format!("el crate gltf rechaza el recurso: {e}")))?;
    let blob: &[u8] = gltf.blob.as_deref().unwrap_or(&[]);
    if blob.is_empty() {
        return Err(corrupt(
            "the GLB brings no BIN chunk; with no embedded buffer there is no geometry to measure"
                .into(),
        ));
    }
    let get_buffer = move |buffer: gltf::Buffer<'_>| match buffer.source() {
        gltf::buffer::Source::Bin => Some(blob),
        gltf::buffer::Source::Uri(_) => None,
    };

    let document = &gltf.document;
    let Some(scene) = document
        .default_scene()
        .or_else(|| document.scenes().next())
    else {
        return Err(corrupt("el GLB no declara ninguna escena".into()));
    };

    // Full hierarchy and structural reads (SAI-027): nodes with parent, skins and clips are validated before measuring primitives.
    // Rest worlds come from the same composition pose sampling uses with no overwrites.
    let node_count = document.nodes().count();
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    let mut locals: Vec<LocalRest> = vec![LocalRest::Matrix(Mat4::IDENTITY); node_count];
    for node in document.nodes() {
        locals[node.index()] = local_rest_of(&node);
        for child in node.children() {
            parents[child.index()] = Some(node.index());
        }
    }
    let nodes: Vec<NodeRest> = parents
        .into_iter()
        .zip(locals)
        .map(|(parent, local)| NodeRest { parent, local })
        .collect();
    let skins = parse_skins(subject, document, &get_buffer)?;
    let animations = parse_animations(subject, document, &get_buffer)?;
    let rest_worlds = compute_worlds(subject, &nodes, &std::collections::HashMap::new())?;
    let rest_skins = skin_matrices(&skins, &rest_worlds);

    let mut primitives: Vec<PrimitiveInfo> = Vec::new();
    let mut primitive_data: Vec<PrimitiveData> = Vec::new();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    // (node, depth): explicit stack, no recursion.
    let mut stack: Vec<(gltf::scene::Node<'_>, usize)> = scene.nodes().map(|n| (n, 0)).collect();
    while let Some((node, depth)) = stack.pop() {
        if depth > 128 {
            return Err(corrupt("node hierarchy too deep".into()));
        }
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let ordinal = primitives.len();
                let skin_index = node.skin().map(|s| s.index());
                // Names are read from the declared JSON (the pinned `gltf`
                // build has no `names` feature); index-keyed, deterministic.
                let json_name = |key: &str, index: usize| -> Option<String> {
                    json.get(key)
                        .and_then(Value::as_array)
                        .and_then(|a| a.get(index))
                        .and_then(|o| o.get("name"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                let label = json_name("meshes", mesh.index())
                    .or_else(|| json_name("nodes", node.index()))
                    .unwrap_or_else(|| format!("primitive-{ordinal}"));
                let (data, triangles) = read_primitive_data(
                    subject,
                    &primitive,
                    &get_buffer,
                    node.index(),
                    skin_index,
                    &skins,
                    ordinal,
                    label,
                )?;
                let posed = posed_positions(&data, &rest_worlds, &rest_skins);
                let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                for p in &posed {
                    if !p.is_finite() {
                        return Err(corrupt("non-finite position in the resource".into()));
                    }
                    lo = lo.min(*p);
                    hi = hi.max(*p);
                }
                min = min.min(lo);
                max = max.max(hi);
                primitives.push(PrimitiveInfo {
                    min: lo,
                    max: hi,
                    vertices: posed.len(),
                    triangles,
                });
                primitive_data.push(data);
            }
        }
        for child in node.children() {
            stack.push((child, depth + 1));
        }
    }
    if primitives.is_empty() {
        return Err(corrupt(
            "no scene node reaches a primitive with POSITION".into(),
        ));
    }
    let geometry = GlbGeometry {
        resource: ResourceRef {
            path: path_label.to_string(),
            hash: content_hash(bytes),
            bytes: bytes.len(),
        },
        min,
        max,
        vertices: primitives.iter().map(|p| p.vertices).sum(),
        triangles: primitives.iter().map(|p| p.triangles).sum(),
        primitives,
        subject: subject.to_string(),
        nodes,
        skins,
        animations,
        primitive_data,
    };
    // Second budget barrier, over what was actually read.
    let read = Declared {
        primitives: geometry.primitives.len(),
        vertices: geometry.vertices,
        triangles: geometry.triangles,
        animation_channels: geometry.animations.iter().map(|a| a.channels.len()).sum(),
        animation_keys: geometry
            .animations
            .iter()
            .flat_map(|a| &a.channels)
            .map(|c| c.times.len())
            .sum(),
    };
    check_budget(subject, &read, budget)?;
    Ok(geometry)
}

/// Reads the declared local file and imports it with [`load_glb_bytes`].
///
/// The path is always a local file: a scheme (`https://…`) or a path with no `.glb` extension is rejected before touching disk. The
/// read error names the subject; nothing is ever written.
pub fn load_glb_path(
    subject: &str,
    path_label: &str,
    budget: &GlbBudget,
) -> Result<GlbGeometry, GlbError> {
    if path_label.contains("://") {
        return Err(GlbError::new(
            subject,
            GLB_EXTERNAL,
            format!("la ruta del recurso es una URI ({path_label}); solo se lee un fichero local"),
        ));
    }
    if !path_label.to_ascii_lowercase().ends_with(".glb") {
        return Err(GlbError::new(
            subject,
            GLB_CORRUPT,
            format!("el recurso declarado no es un .glb binario: {path_label}"),
        ));
    }
    let bytes = std::fs::read(path_label).map_err(|e| {
        GlbError::new(
            subject,
            GLB_IO,
            format!("no se puede leer el recurso local {path_label}: {e}"),
        )
    })?;
    load_glb_bytes(subject, path_label, &bytes, budget)
}

/// Posed measure of a subject (SAI-027): the subject's measure with the instant's envelopes, plus the limb-end marker and joint
/// positions in the world. It lives in this module (and not as new `SubjectMeasure` fields in `scene`) because
/// `Brief::revision` hashes `scene.rs` byte by byte: touching that file would rotate the base revision and current patches. Integration
/// may elevate these fields to the measure when it regenerates evidences.
#[derive(Clone, Debug, PartialEq)]
pub struct PosedSubjectMeasure {
    /// Measure of the subject with posed envelopes and posed hash.
    pub measure: crate::scene::SubjectMeasure,
    /// Sampled clip; `None` is rest at t=0.
    pub clip: Option<usize>,
    /// Sampled instant in seconds.
    pub time: f32,
    /// Posed marker: last joint of the first skin, in the world; `None` if the resource has no skin.
    pub marker: Option<Vec3>,
    /// Posed positions of all joints (skins in order, joints in their order), in the world.
    pub joint_positions: Vec<Vec3>,
}

impl crate::scene::Subject {
    /// Measures a GLB subject's posed detailed view (SAI-027): the same affine fit as `measure_with_glb` —scale and anchor derived
    /// from the REST envelope, so the pose moves the actor without rescaling it— applied to envelopes sampled with
    /// [`GlbGeometry::pose_at`]. The hash includes the full resource, the clip, the instant bits and the posed content hash:
    /// changing only the clip invalidates it and asking the same instant in another order reproduces it. An unsupported channel
    /// or a clipless instant is a located [`GlbError`] and no measure: never rest certified as pose.
    pub fn measure_with_glb_at_time(
        &self,
        bytes: &[u8],
        budget: &GlbBudget,
        clip: Option<usize>,
        time: f32,
    ) -> Result<PosedSubjectMeasure, GlbError> {
        self.validate()?;
        let (path, fallback_size) = match &self.shape {
            crate::scene::SubjectShape::Glb {
                path,
                fallback_size,
            } => (path.clone(), *fallback_size),
            crate::scene::SubjectShape::Box { .. } => {
                return Err(GlbError::new(
                    self.id.clone(),
                    SUBJECT_INVALID,
                    "measure_with_glb_at_time sobre un sujeto caja: sobran los bytes del recurso",
                ));
            }
        };
        let geometry = load_glb_bytes(&self.id, &path, bytes, budget)?;
        let native_size = geometry.size();
        if !(native_size.x > 0.0 && native_size.y > 0.0 && native_size.z > 0.0) {
            return Err(GlbError::new(
                self.id.clone(),
                GLB_UNSUPPORTED,
                "degenerate native envelope (zero size on some axis)",
            ));
        }
        let pose = geometry.pose_at(clip, time)?;
        let fallback = Vec3::from_array(fallback_size);
        let scale = fallback / native_size;
        let offset = super::anchor_offset(fallback, self.anchor);
        let fit = |p: Vec3| (p - geometry.min) * scale + offset;
        let primitives: Vec<(Vec3, Vec3, usize, usize)> = pose
            .primitives
            .iter()
            .map(|p| (fit(p.min), fit(p.max), p.vertices, p.triangles))
            .collect();
        let joints_local: Vec<Vec3> = pose
            .joint_positions
            .iter()
            .flat_map(|skin| skin.iter().map(|p| fit(*p)))
            .collect();
        let marker_local = pose
            .joint_positions
            .first()
            .and_then(|skin| skin.last())
            .map(|p| fit(*p));
        let shape_fp = format!(
            "glb-posed:{}:{}:{}:bytes={}:clip={:?}:t_bits={}:pose={}",
            path,
            super::bits3(fallback_size),
            geometry.resource.hash,
            geometry.resource.bytes,
            clip,
            time.to_bits(),
            pose.content_hash
        );
        let measure = self.build(
            crate::scene::SubjectView::Detailed,
            fit(pose.min),
            fit(pose.max),
            primitives,
            scale,
            Some(geometry.resource),
            shape_fp,
        );
        let rotation = Quat::from_euler(
            glam::EulerRot::XYZ,
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
        );
        let origin = Vec3::from_array(self.position);
        let to_world = |p: Vec3| rotation * p + origin;
        Ok(PosedSubjectMeasure {
            measure,
            clip,
            time,
            marker: marker_local.map(to_world),
            joint_positions: joints_local.iter().map(|p| to_world(*p)).collect(),
        })
    }
}

/// Reads a primitive: acceptability, bound positions and, with skin, joints and weights validated per vertex. Returns the bound
/// data and triangle count; the envelope is computed by the caller with the proper worlds (rest or an instant).
/// llamante con los mundos adecuados (reposo o un instante).
#[allow(clippy::too_many_arguments)]
fn read_primitive_data<'s, F>(
    subject: &str,
    primitive: &gltf::mesh::Primitive<'_>,
    get_buffer: &F,
    mesh_node: usize,
    skin_index: Option<usize>,
    skins: &[SkinData],
    ordinal: usize,
    label: String,
) -> Result<(PrimitiveData, usize), GlbError>
where
    F: Clone + Fn(gltf::Buffer<'_>) -> Option<&'s [u8]>,
{
    let corrupt = |m: String| GlbError::new(subject, GLB_CORRUPT, m);
    if primitive.mode() != gltf::mesh::Mode::Triangles {
        return Err(GlbError::new(
            subject,
            GLB_UNSUPPORTED,
            "primitive that is not triangles; the measured silhouette requires mode TRIANGLES",
        ));
    }
    if primitive.material().alpha_mode() != gltf::material::AlphaMode::Opaque {
        return Err(GlbError::new(
            subject,
            GLB_UNSUPPORTED,
            "primitiva no opaca; solo se admiten materiales opacos",
        ));
    }
    let reader = primitive.reader(get_buffer.clone());
    let Some(positions) = reader.read_positions() else {
        return Err(corrupt(
            "primitiva sin POSITION legible en el buffer embebido".into(),
        ));
    };
    let mut bound: Vec<Vec3> = Vec::new();
    for p in positions {
        let v = Vec3::from_array(p);
        if !v.is_finite() {
            return Err(corrupt("non-finite position in the resource".into()));
        }
        bound.push(v);
    }
    if bound.is_empty() {
        return Err(corrupt("primitive with no vertices".into()));
    }
    // SAI-081: indices and normals are read (and bounds-checked) here so
    // the canonical import can rebuild indexed meshes; a bad index is a
    // corrupt resource, never a clamped or dropped triangle.
    let indices: Vec<u32> = match reader.read_indices() {
        Some(raw) => raw.into_u32().collect(),
        None => (0..u32::try_from(bound.len()).unwrap_or(u32::MAX)).collect(),
    };
    if !indices.len().is_multiple_of(3) {
        return Err(corrupt(format!(
            "primitive {ordinal}: {} indices is not a multiple of three",
            indices.len()
        )));
    }
    for (corner, index) in indices.iter().enumerate() {
        if usize::try_from(*index).unwrap_or(usize::MAX) >= bound.len() {
            return Err(corrupt(format!(
                "primitive {ordinal}: index {index} at corner {corner} is out of bounds for {} vertices",
                bound.len()
            )));
        }
    }
    for (t, tri) in indices.as_chunks::<3>().0.iter().enumerate() {
        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
            return Err(corrupt(format!(
                "primitive {ordinal}: triangle {t} repeats an index"
            )));
        }
    }
    let triangles = indices.len() / 3;
    let normals: Vec<Vec3> = match reader.read_normals() {
        Some(raw) => {
            let read: Vec<Vec3> = raw.map(Vec3::from_array).collect();
            if read.len() != bound.len() {
                return Err(corrupt(format!(
                    "primitive {ordinal}: {} positions but {} normals",
                    bound.len(),
                    read.len()
                )));
            }
            if read.iter().any(|n| !n.is_finite()) {
                return Err(corrupt(format!(
                    "primitive {ordinal}: a normal is not finite"
                )));
            }
            read
        }
        None => Vec::new(),
    };
    let (mut joints, mut weights) = (Vec::new(), Vec::new());
    if let Some(skin) = skin_index {
        if primitive.morph_targets().count() > 0 {
            return Err(GlbError::new(
                subject,
                GLB_UNSUPPORTED,
                format!(
                    "primitive {ordinal} with morph targets and skin {skin}; morphing over skins is outside the admitted subset"
                ),
            ));
        }
        let Some(skin_data) = skins.get(skin) else {
            return Err(corrupt(format!(
                "primitiva {ordinal} referencia la piel {skin}, que el recurso no declara"
            )));
        };
        let Some(raw_joints) = reader.read_joints(0) else {
            return Err(corrupt(format!(
                "primitiva {ordinal} con piel {skin} sin JOINTS_0 legible en el buffer embebido"
            )));
        };
        let joints_u16: Vec<[u16; 4]> = raw_joints.into_u16().collect();
        let Some(raw_weights) = reader.read_weights(0) else {
            return Err(corrupt(format!(
                "primitiva {ordinal} con piel {skin} sin WEIGHTS_0 legible en el buffer embebido"
            )));
        };
        let weights_f32: Vec<[f32; 4]> = raw_weights.into_f32().collect();
        if joints_u16.len() != bound.len() || weights_f32.len() != bound.len() {
            return Err(corrupt(format!(
                "primitiva {ordinal} con piel {skin}: {} posiciones, {} JOINTS_0 y {} WEIGHTS_0",
                bound.len(),
                joints_u16.len(),
                weights_f32.len()
            )));
        }
        // Valid weights: finite, in [0, 1] and summing to 1 (±0.01, covering normalized integer formats quantization). A joint outside
        // the skin's list also rejects.
        let joint_count = skin_data.joints.len();
        for (vertex, (js, ws)) in joints_u16.iter().zip(&weights_f32).enumerate() {
            for (slot, joint) in js.iter().enumerate() {
                if *joint as usize >= joint_count {
                    return Err(corrupt(format!(
                        "primitive {ordinal} with skin {skin}: vertex {vertex} references joint {} in JOINTS_0 (component {slot}), outside the list of {joint_count} joints",
                        *joint as usize
                    )));
                }
            }
            let sum: f32 = ws.iter().sum();
            if ws
                .iter()
                .any(|w| !w.is_finite() || *w < -1e-6 || *w > 1.0 + 1e-6)
            {
                return Err(corrupt(format!(
                    "primitive {ordinal} with skin {skin}: vertex {vertex} has an out-of-range weight in WEIGHTS_0 ({ws:?})"
                )));
            }
            if (sum - 1.0).abs() > 0.01 {
                return Err(corrupt(format!(
                    "primitive {ordinal} with skin {skin}: vertex {vertex} has unnormalized weights in WEIGHTS_0 (summing {sum})"
                )));
            }
            joints.push([
                js[0] as usize,
                js[1] as usize,
                js[2] as usize,
                js[3] as usize,
            ]);
            weights.push([
                ws[0].clamp(0.0, 1.0),
                ws[1].clamp(0.0, 1.0),
                ws[2].clamp(0.0, 1.0),
                ws[3].clamp(0.0, 1.0),
            ]);
        }
    }
    Ok((
        PrimitiveData {
            mesh_node,
            skin: skin_index,
            label,
            positions: bound,
            normals,
            indices,
            joints,
            weights,
        },
        triangles,
    ))
}

/// SAI-081: an asset-pack entry is refused on license/provenance grounds
/// (unknown license without an explicit override, or a source whose
/// redistribution is not assumed, such as Mixamo).
pub const GLB_LICENSE: &str = "glb_license_refused";
/// SAI-081: an import path escapes its declared base directory (or is an
/// absolute path / URI), so it is refused before anything is read.
pub const GLB_TRAVERSAL: &str = "glb_path_outside_pack";
/// SAI-081: an export request is invalid (shear/mirroring placement,
/// invalid material, duplicate or empty part ids, invalid mesh).
pub const GLB_EXPORT_INVALID: &str = "glb_export_invalid";
/// SAI-081: a pack manifest entry is malformed (digest format, duplicates).
pub const GLB_PACK_INVALID: &str = "glb_pack_invalid";

// ---------------------------------------------------------------------
// SAI-081: optional interop — canonical import, deterministic export
// and external asset-pack provenance. Feature `glb-interop` (off by
// default, no new dependency): the core measure path above is
// unchanged, and procedural generation stays the primary asset
// source; GLB is a complement that is only accepted through the
// bounded, explicit gates below. Units are glTF meters, Y-up, with
// no conversion, exactly as in the SAI-026 path.
// ---------------------------------------------------------------------

#[cfg(feature = "glb-interop")]
mod interop {
    use super::*;
    use crate::geometry::meshgen::generate;
    use crate::geometry::{
        Budget as GeometryBudget, Mesh as GeometryMesh, MeshData, ShapeDescriptor, Vertex,
        content_id,
    };
    use crate::scene::Meter;
    use glam::{Mat3, Mat4, Vec3};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fmt;
    use std::path::{Component, Path};

    /// Options of the canonical import ([`import_canonical`]).
    #[derive(Clone, Debug)]
    pub struct CanonicalImportOptions {
        /// When true (default), a document declaring skins or animations
        /// is refused as `glb_unsupported`: canonical import is static.
        /// When false, the rest/bind pose is imported and the result
        /// reports `skinned`/`animations` so nothing reads as posed.
        pub static_only: bool,
        /// glTF extensions (`extensionsUsed`/`extensionsRequired`) the
        /// caller explicitly admits. Any other declared extension is
        /// refused by name; there is no silent approximation.
        pub allow_extensions: Vec<String>,
        /// SAI-069 per-mesh budget applied to every imported part.
        pub geometry_budget: GeometryBudget,
    }
    impl Default for CanonicalImportOptions {
        fn default() -> Self {
            Self {
                static_only: true,
                allow_extensions: Vec::new(),
                geometry_budget: GeometryBudget::default(),
            }
        }
    }

    /// One canonical part of an imported asset: a generated-geometry
    /// [`GeometryMesh`] (SAI-069 identity and validation) plus its
    /// resource-space bounds in meters.
    #[derive(Clone, Debug, PartialEq)]
    pub struct ImportedPart {
        /// Deterministic id: `glb:<resource-hash-12>:<ordinal>:<label>`.
        pub id: String,
        /// Mesh or node name declared in the resource, else the ordinal label.
        pub name: String,
        /// Canonical mesh (positions in resource meters, rest pose).
        pub mesh: GeometryMesh,
        /// Minimum corner of the part bounds, in meters.
        pub bounds_min: [f32; 3],
        /// Maximum corner of the part bounds, in meters.
        pub bounds_max: [f32; 3],
    }
    impl ImportedPart {
        /// Part dimensions per axis (`bounds_max - bounds_min`), meters.
        pub fn dimensions(&self) -> [f32; 3] {
            [
                self.bounds_max[0] - self.bounds_min[0],
                self.bounds_max[1] - self.bounds_min[1],
                self.bounds_max[2] - self.bounds_min[2],
            ]
        }
        /// Triangle count of the canonical mesh.
        pub fn triangles(&self) -> usize {
            self.mesh.triangles()
        }
    }

    /// A GLB imported into canonical geometry: one part per primitive,
    /// in read order, with the resource identity pinned by hash.
    #[derive(Clone, Debug, PartialEq)]
    pub struct ImportedAsset {
        /// Declared path plus blake3 of the exact bytes (SAI-026).
        pub resource: ResourceRef,
        /// Canonical parts in read order.
        pub parts: Vec<ImportedPart>,
        /// Whether any primitive was skinned (only true when the caller
        /// admitted non-static import; positions are then the rest pose).
        pub skinned: bool,
        /// Number of animation clips declared (admitted only non-statically).
        pub animations: usize,
        /// Joint envelope of all parts, in meters.
        pub bounds_min: [f32; 3],
        /// Maximum corner of the joint envelope, in meters.
        pub bounds_max: [f32; 3],
    }

    /// Rejects declared glTF extensions outside the caller's allowlist.
    fn check_extensions(subject: &str, json: &Value, allow: &[String]) -> Result<(), GlbError> {
        for key in ["extensionsRequired", "extensionsUsed"] {
            let Some(list) = json.get(key).and_then(Value::as_array) else {
                continue;
            };
            for entry in list {
                let Some(name) = entry.as_str() else {
                    return Err(GlbError::new(
                        subject,
                        GLB_CORRUPT,
                        format!("{key} declares a non-string extension name"),
                    ));
                };
                if !allow.iter().any(|a| a == name) {
                    return Err(GlbError::new(
                        subject,
                        GLB_UNSUPPORTED,
                        format!(
                            "declares extension {name} ({key}); not in the admitted list, no silent approximation"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
    /// Normal matrix of a world transform (inverse-transpose, upper 3x3):
    /// the correct direction transform under non-uniform scale.
    fn normal_matrix(world: &Mat4) -> Mat3 {
        let m = Mat3::from_cols(
            world.x_axis.truncate(),
            world.y_axis.truncate(),
            world.z_axis.truncate(),
        );
        m.inverse().transpose()
    }

    /// Builds one canonical mesh from a primitive's rest-posed data.
    /// Declared normals are preserved (transformed and renormalized);
    /// without them, SAI-069 indexed-mesh generation computes smooth
    /// area-weighted normals and refuses unreachable vertices.
    fn canonical_mesh(
        subject: &str,
        data: &PrimitiveData,
        posed: &[Vec3],
        normal_mat: Mat3,
        budget: &GeometryBudget,
    ) -> Result<GeometryMesh, GlbError> {
        if data.normals.is_empty() {
            let descriptor = ShapeDescriptor::IndexedMesh(MeshData {
                vertices: posed.iter().map(|p| p.to_array().map(Meter)).collect(),
                indices: data.indices.clone(),
            });
            return generate(&descriptor, budget).map_err(|e| {
                GlbError::new(
                    subject,
                    GLB_CORRUPT,
                    format!(
                        "primitive {} is not a valid indexed mesh: {}",
                        data.label, e
                    ),
                )
            });
        }
        let mut vertices = Vec::with_capacity(posed.len());
        for (i, (p, n)) in posed.iter().zip(&data.normals).enumerate() {
            let rotated = normal_mat * *n;
            if !rotated.is_finite() || rotated.dot(rotated) == 0.0 {
                return Err(GlbError::new(
                    subject,
                    GLB_CORRUPT,
                    format!(
                        "primitive {}: vertex {i} has a degenerate transformed normal",
                        data.label
                    ),
                ));
            }
            vertices.push(Vertex {
                position: p.to_array(),
                normal: rotated.normalize().to_array(),
            });
        }
        let mut mesh = GeometryMesh {
            id: crate::geometry::MeshId::new(String::new()),
            source: "glb_import",
            vertices,
            indices: data.indices.clone(),
        };
        mesh.id = content_id(&mesh.canonical_bytes());
        mesh.validate(budget).map_err(|e| {
            GlbError::new(
                subject,
                GLB_CORRUPT,
                format!("primitive {} fails canonical validation: {}", data.label, e),
            )
        })?;
        Ok(mesh)
    }

    /// Converts an already accepted [`GlbGeometry`] (SAI-026/027 path)
    /// into canonical parts. The resource was measured under
    /// [`GlbBudget`]; each part additionally passes the SAI-069 budget.
    fn to_canonical(
        subject: &str,
        geometry: &GlbGeometry,
        options: &CanonicalImportOptions,
    ) -> Result<ImportedAsset, GlbError> {
        let skinned = geometry.primitive_data.iter().any(|d| d.skin.is_some());
        if options.static_only && (skinned || !geometry.animations.is_empty()) {
            return Err(GlbError::new(
                subject,
                GLB_UNSUPPORTED,
                format!(
                    "declares {} skin(s) and {} animation clip(s); canonical import is static-only (set static_only=false to admit the rest pose explicitly)",
                    geometry.skins.len(),
                    geometry.animations.len()
                ),
            ));
        }
        let total: usize = geometry.primitives.iter().map(|p| p.triangles).sum();
        if u32::try_from(total).unwrap_or(u32::MAX) > options.geometry_budget.max_total_triangles {
            return Err(GlbError::new(
                subject,
                GLB_OVER_BUDGET,
                format!(
                    "triangles declared {total} exceed the composite budget of {}",
                    options.geometry_budget.max_total_triangles
                ),
            ));
        }
        let worlds = compute_worlds(subject, &geometry.nodes, &std::collections::HashMap::new())?;
        let skin_mats = skin_matrices(&geometry.skins, &worlds);
        let mut parts = Vec::with_capacity(geometry.primitive_data.len());
        let mut bounds_min = [f32::INFINITY; 3];
        let mut bounds_max = [f32::NEG_INFINITY; 3];
        for (ordinal, data) in geometry.primitive_data.iter().enumerate() {
            let posed = posed_positions(data, &worlds, &skin_mats);
            let mesh = canonical_mesh(
                subject,
                data,
                &posed,
                normal_matrix(&worlds[data.mesh_node]),
                &options.geometry_budget,
            )?;
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in &posed {
                let a = p.to_array();
                for k in 0..3 {
                    lo[k] = lo[k].min(a[k]);
                    hi[k] = hi[k].max(a[k]);
                }
            }
            for k in 0..3 {
                bounds_min[k] = bounds_min[k].min(lo[k]);
                bounds_max[k] = bounds_max[k].max(hi[k]);
            }
            parts.push(ImportedPart {
                id: format!(
                    "glb:{}:{ordinal}:{}",
                    &geometry.resource.hash[..12],
                    data.label
                ),
                name: data.label.clone(),
                mesh,
                bounds_min: lo,
                bounds_max: hi,
            });
        }
        Ok(ImportedAsset {
            resource: geometry.resource.clone(),
            parts,
            skinned,
            animations: geometry.animations.len(),
            bounds_min,
            bounds_max,
        })
    }

    /// Imports a self-contained GLB in memory into canonical geometry
    /// (SAI-081), on top of the bounded SAI-026 load: finite vertices,
    /// index bounds, budgets and declared units (meters, Y-up) are
    /// enforced by that path before any part is built, and declared
    /// glTF extensions outside `options.allow_extensions` are refused.
    /// A rejected resource yields no partial asset.
    pub fn import_canonical(
        subject: &str,
        path_label: &str,
        bytes: &[u8],
        budget: &GlbBudget,
        options: &CanonicalImportOptions,
    ) -> Result<ImportedAsset, GlbError> {
        let json = preflight(subject, bytes, budget)?;
        check_extensions(subject, &json, &options.allow_extensions)?;
        let geometry = load_glb_bytes(subject, path_label, bytes, budget)?;
        to_canonical(subject, &geometry, options)
    }

    /// Lexical pack-path gate shared by pack manifests and local import:
    /// relative only, no `..`, no absolute prefix, no URI, no backslash.
    pub fn validate_pack_path(subject: &str, path: &str) -> Result<(), GlbError> {
        let bad = |m: String| GlbError::new(subject, GLB_TRAVERSAL, m);
        if path.is_empty() || path.contains('\0') || path.contains('\\') {
            return Err(bad(format!("invalid pack path {path:?}")));
        }
        if path.contains("://") {
            return Err(bad(format!(
                "pack path {path:?} is a URI; only local relative paths are admitted"
            )));
        }
        let p = Path::new(path);
        if p.is_absolute() {
            return Err(bad(format!("pack path {path:?} is absolute")));
        }
        for component in p.components() {
            match component {
                Component::Normal(_) => {}
                Component::CurDir => {
                    return Err(bad(format!("pack path {path:?} contains a `.` component")));
                }
                _ => {
                    return Err(bad(format!(
                        "pack path {path:?} escapes its base (`..`, root or prefix component)"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Reads a `.glb` strictly under `base` and loads it with the
    /// SAI-026 path: the lexical gate above runs first, then the
    /// canonicalized file must stay inside the canonicalized base
    /// (symlink escapes included), and its size is checked against
    /// the budget before any byte is read.
    pub fn load_glb_under(
        subject: &str,
        base: &Path,
        relative: &str,
        budget: &GlbBudget,
    ) -> Result<GlbGeometry, GlbError> {
        validate_pack_path(subject, relative)?;
        if !relative.to_ascii_lowercase().ends_with(".glb") {
            return Err(GlbError::new(
                subject,
                GLB_CORRUPT,
                format!("the resource under the pack base is not a .glb: {relative}"),
            ));
        }
        let io = |m: String| GlbError::new(subject, GLB_IO, m);
        let base_canonical = std::fs::canonicalize(base).map_err(|e| {
            io(format!(
                "cannot canonicalize pack base {}: {e}",
                base.display()
            ))
        })?;
        let joined = base_canonical.join(relative);
        let canonical = std::fs::canonicalize(&joined).map_err(|e| {
            io(format!(
                "cannot resolve {relative} under the pack base: {e}"
            ))
        })?;
        if !canonical.starts_with(&base_canonical) {
            return Err(GlbError::new(
                subject,
                GLB_TRAVERSAL,
                format!(
                    "{relative} resolves outside the pack base {}",
                    base.display()
                ),
            ));
        }
        let size = std::fs::metadata(&canonical)
            .map_err(|e| io(format!("cannot stat {relative}: {e}")))?
            .len();
        if size as usize > budget.max_bytes {
            return Err(over(
                subject,
                "bytes del GLB",
                size as usize,
                budget.max_bytes,
            ));
        }
        let bytes =
            std::fs::read(&canonical).map_err(|e| io(format!("cannot read {relative}: {e}")))?;
        load_glb_bytes(subject, relative, &bytes, budget)
    }

    /// [`load_glb_under`] plus canonical conversion in one call.
    pub fn import_canonical_under(
        subject: &str,
        base: &Path,
        relative: &str,
        budget: &GlbBudget,
        options: &CanonicalImportOptions,
    ) -> Result<ImportedAsset, GlbError> {
        let geometry = load_glb_under(subject, base, relative, budget)?;
        to_canonical(subject, &geometry, options)
    }

    /// Opaque PBR material of an exported part (SAI-081).
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExportMaterial {
        /// Material name (deduplicated by full parameter value on export).
        pub name: String,
        /// Linear RGBA base color factor; each component in [0, 1], alpha opaque (1).
        pub base_color: [f32; 4],
        /// Metallic factor in [0, 1].
        pub metallic: f32,
        /// Roughness factor in [0, 1].
        pub roughness: f32,
    }
    impl Default for ExportMaterial {
        fn default() -> Self {
            Self {
                name: "default".to_string(),
                base_color: [1.0, 1.0, 1.0, 1.0],
                metallic: 0.0,
                roughness: 1.0,
            }
        }
    }
    impl ExportMaterial {
        fn validate(&self, subject: &str) -> Result<(), GlbError> {
            let bad = |m: String| GlbError::new(subject, GLB_EXPORT_INVALID, m);
            if self.name.is_empty() {
                return Err(bad("material name is empty".into()));
            }
            for (i, c) in self.base_color.iter().enumerate() {
                if !c.is_finite() || !(0.0..=1.0).contains(c) {
                    return Err(bad(format!("base_color[{i}] must be finite and in [0, 1]")));
                }
            }
            if self.base_color[3] != 1.0 {
                return Err(bad(
                    "export is opaque-only: base_color alpha must be 1".into()
                ));
            }
            for (name, v) in [("metallic", self.metallic), ("roughness", self.roughness)] {
                if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                    return Err(bad(format!("{name} must be finite and in [0, 1]")));
                }
            }
            Ok(())
        }
    }

    /// One part to export: a canonical SAI-069 mesh plus its placement.
    /// `id` is hierarchical (`namespace/part`); empty segments, leading
    /// or trailing `/` and duplicates are refused, never renamed.
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExportPart {
        /// Stable hierarchical part id (also the manifest key).
        pub id: String,
        /// Canonical mesh to write (validated before any byte is built).
        pub mesh: GeometryMesh,
        /// Material of this part.
        pub material: ExportMaterial,
        /// Node translation in meters.
        pub translation: [f32; 3],
        /// Node rotation quaternion `[x, y, z, w]` (normalized on export).
        pub rotation_xyzw: [f32; 4],
        /// Node scale; every component finite and non-zero.
        pub scale: [f32; 3],
    }
    impl ExportPart {
        /// Identity-placement part with the default material.
        pub fn new(id: impl Into<String>, mesh: GeometryMesh) -> Self {
            Self {
                id: id.into(),
                mesh,
                material: ExportMaterial::default(),
                translation: [0.0; 3],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            }
        }
    }

    /// Options of [`export_glb_parts`].
    #[derive(Clone, Debug)]
    pub struct ExportOptions {
        /// `asset.generator` string written into the GLB.
        pub generator: String,
        /// SAI-069 budget every exported mesh must pass.
        pub geometry_budget: GeometryBudget,
    }
    impl Default for ExportOptions {
        fn default() -> Self {
            Self {
                generator: "saiakera-sai081".to_string(),
                geometry_budget: GeometryBudget::default(),
            }
        }
    }

    /// Manifest record of one exported part (round-trip identity).
    #[derive(Clone, Debug, PartialEq, serde::Serialize)]
    pub struct ExportManifestPart {
        /// Hierarchical part id.
        pub id: String,
        /// Immediate parent node id (`asset_id` for top-level parts).
        pub parent_id: String,
        /// SAI-069 mesh id of the exported geometry.
        pub mesh_id: String,
        /// Material name assigned in the GLB.
        pub material: String,
        /// Vertex count.
        pub vertices: usize,
        /// Triangle count.
        pub triangles: usize,
        /// Mesh-space bounds minimum (meters).
        pub bounds_min: [f32; 3],
        /// Mesh-space bounds maximum (meters).
        pub bounds_max: [f32; 3],
    }

    /// Deterministic export manifest (SAI-081): the GLB digest plus the
    /// per-part identities a round-trip must preserve. Serialized with
    /// sorted keys (serde_json default), so equal exports give equal
    /// manifest bytes.
    #[derive(Clone, Debug, PartialEq, serde::Serialize)]
    pub struct ExportManifest {
        /// Manifest schema tag.
        pub schema: String,
        /// Manifest version.
        pub version: u32,
        /// Asset id (root node name).
        pub asset_id: String,
        /// Declared units; always `"m"` (glTF meters, no conversion).
        pub units: String,
        /// Declared axis convention; always `"Y-up"`.
        pub axis: &'static str,
        /// Blake3 hex of the exact GLB bytes.
        pub glb_digest: String,
        /// GLB size in bytes.
        pub glb_bytes: usize,
        /// Exported parts in input order.
        pub parts: Vec<ExportManifestPart>,
    }
    impl ExportManifest {
        /// Canonical JSON bytes of this manifest.
        pub fn to_bytes(&self) -> Vec<u8> {
            serde_json::to_vec(self).unwrap_or_default()
        }
    }

    /// Result of an export: the GLB bytes and their manifest.
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExportedGlb {
        /// Self-contained GLB bytes (single embedded buffer, no URIs).
        pub bytes: Vec<u8>,
        /// Round-trip manifest naming the same bytes by digest.
        pub manifest: ExportManifest,
    }

    /// One output node under construction (hierarchy from part ids).
    struct NodeOut {
        name: String,
        mesh: Option<usize>,
        translation: Option<[f32; 3]>,
        rotation: Option<[f32; 4]>,
        scale: Option<[f32; 3]>,
        children: Vec<usize>,
    }

    fn validate_part_id(subject: &str, id: &str) -> Result<Vec<String>, GlbError> {
        let bad = |m: String| GlbError::new(subject, GLB_EXPORT_INVALID, m);
        if id.is_empty() || id.starts_with('/') || id.ends_with('/') {
            return Err(bad(format!("invalid part id {id:?}")));
        }
        let segments: Vec<String> = id.split('/').map(str::to_string).collect();
        if segments.iter().any(|s| s.is_empty() || s.contains('\\')) {
            return Err(bad(format!(
                "part id {id:?} has an empty or invalid segment"
            )));
        }
        Ok(segments)
    }

    /// Exports static canonical parts to a self-contained GLB with
    /// materials and node hierarchy (SAI-081, AC1). Deterministic:
    /// equal inputs give byte-identical GLBs (no clock, no map order;
    /// JSON chunk space-padded, BIN zero-padded to 4 bytes). Fidelity
    /// limits, stated honestly: positions/normals are binary f32 and
    /// indices u32, so geometry round-trips exactly; node TRS is
    /// decomposed f32, so a placement round-trips up to f32 rounding
    /// (dimensions agree within 1e-4 m in the tests). Skinning,
    /// animation and morphs are out of scope and never emitted.
    pub fn export_glb_parts(
        asset_id: &str,
        parts: &[ExportPart],
        options: &ExportOptions,
    ) -> Result<ExportedGlb, GlbError> {
        let subject = asset_id.to_string();
        let bad = |m: String| GlbError::new(&subject, GLB_EXPORT_INVALID, m);
        if asset_id.is_empty() || parts.is_empty() {
            return Err(bad("asset_id and at least one part are required".into()));
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut materials: Vec<ExportMaterial> = Vec::new();
        let mut manifest_parts: Vec<ExportManifestPart> = Vec::with_capacity(parts.len());
        let mut bin: Vec<u8> = Vec::new();
        let mut buffer_views: Vec<Value> = Vec::new();
        let mut accessors: Vec<Value> = Vec::new();
        let mut meshes: Vec<Value> = Vec::with_capacity(parts.len());
        // Node tree: root (asset) -> namespace nodes -> part leaf nodes.
        let mut nodes: Vec<NodeOut> = vec![NodeOut {
            name: asset_id.to_string(),
            mesh: None,
            translation: None,
            rotation: None,
            scale: None,
            children: Vec::new(),
        }];
        let mut node_by_path: BTreeMap<String, usize> = BTreeMap::new();
        node_by_path.insert(String::new(), 0);
        for part in parts {
            if !seen.insert(part.id.as_str()) {
                return Err(bad(format!("duplicate part id {:?}", part.id)));
            }
            let segments = validate_part_id(&subject, &part.id)?;
            part.material.validate(&subject)?;
            part.mesh.validate(&options.geometry_budget).map_err(|e| {
                GlbError::new(
                    &subject,
                    GLB_EXPORT_INVALID,
                    format!("part {:?} mesh is invalid: {}", part.id, e),
                )
            })?;
            if part.translation.iter().any(|v| !v.is_finite())
                || part.rotation_xyzw.iter().any(|v| !v.is_finite())
                || part.scale.iter().any(|v| !v.is_finite() || *v == 0.0)
            {
                return Err(bad(format!(
                    "part {:?} placement is not finite / zero scale",
                    part.id
                )));
            }
            let quat_len: f32 = part.rotation_xyzw.iter().map(|v| v * v).sum::<f32>().sqrt();
            if !quat_len.is_finite() || quat_len <= 1e-6 {
                return Err(bad(format!(
                    "part {:?} rotation quaternion is degenerate",
                    part.id
                )));
            }
            let material_index = match materials.iter().position(|m| *m == part.material) {
                Some(i) => i,
                None => {
                    materials.push(part.material.clone());
                    materials.len() - 1
                }
            };
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for v in &part.mesh.vertices {
                for k in 0..3 {
                    lo[k] = lo[k].min(v.position[k]);
                    hi[k] = hi[k].max(v.position[k]);
                }
            }
            let view = |bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8]| -> usize {
                let offset = bin.len();
                bin.extend_from_slice(data);
                views.push(serde_json::json!({
                    "buffer": 0, "byteOffset": offset, "byteLength": data.len()
                }));
                views.len() - 1
            };
            let mut pos_bytes = Vec::with_capacity(part.mesh.vertices.len() * 12);
            for v in &part.mesh.vertices {
                for c in v.position {
                    pos_bytes.extend_from_slice(&c.to_le_bytes());
                }
            }
            let mut nrm_bytes = Vec::with_capacity(part.mesh.vertices.len() * 12);
            for v in &part.mesh.vertices {
                for c in v.normal {
                    nrm_bytes.extend_from_slice(&c.to_le_bytes());
                }
            }
            let mut idx_bytes = Vec::with_capacity(part.mesh.indices.len() * 4);
            for i in &part.mesh.indices {
                idx_bytes.extend_from_slice(&i.to_le_bytes());
            }
            let pos_view = view(&mut bin, &mut buffer_views, &pos_bytes);
            let nrm_view = view(&mut bin, &mut buffer_views, &nrm_bytes);
            let idx_view = view(&mut bin, &mut buffer_views, &idx_bytes);
            let pos_acc = accessors.len();
            accessors.push(serde_json::json!({
                "bufferView": pos_view, "componentType": 5126,
                "count": part.mesh.vertices.len(), "type": "VEC3",
                "min": lo, "max": hi
            }));
            let nrm_acc = accessors.len();
            accessors.push(serde_json::json!({
                "bufferView": nrm_view, "componentType": 5126,
                "count": part.mesh.vertices.len(), "type": "VEC3"
            }));
            let idx_acc = accessors.len();
            accessors.push(serde_json::json!({
                "bufferView": idx_view, "componentType": 5125,
                "count": part.mesh.indices.len(), "type": "SCALAR"
            }));
            let mesh_index = meshes.len();
            meshes.push(serde_json::json!({
                "name": segments.last().cloned().unwrap_or_default(),
                "primitives": [{
                    "attributes": { "NORMAL": nrm_acc, "POSITION": pos_acc },
                    "indices": idx_acc,
                    "material": material_index
                }]
            }));
            // Hierarchy: intermediate namespace nodes, then the leaf.
            let mut parent_path = String::new();
            let mut parent_node = 0usize;
            for segment in &segments[..segments.len() - 1] {
                let child_path = if parent_path.is_empty() {
                    segment.clone()
                } else {
                    format!("{parent_path}/{segment}")
                };
                parent_node = match node_by_path.get(&child_path) {
                    Some(&i) => i,
                    None => {
                        let i = nodes.len();
                        nodes.push(NodeOut {
                            name: segment.clone(),
                            mesh: None,
                            translation: None,
                            rotation: None,
                            scale: None,
                            children: Vec::new(),
                        });
                        nodes[parent_node].children.push(i);
                        node_by_path.insert(child_path.clone(), i);
                        i
                    }
                };
                parent_path = child_path;
            }
            let parent_id = if parent_path.is_empty() {
                asset_id.to_string()
            } else {
                format!("{asset_id}/{parent_path}")
            };
            let normalized: [f32; 4] = [
                part.rotation_xyzw[0] / quat_len,
                part.rotation_xyzw[1] / quat_len,
                part.rotation_xyzw[2] / quat_len,
                part.rotation_xyzw[3] / quat_len,
            ];
            let leaf = nodes.len();
            nodes.push(NodeOut {
                name: segments.last().cloned().unwrap_or_default(),
                mesh: Some(mesh_index),
                translation: (part.translation != [0.0; 3]).then_some(part.translation),
                rotation: (normalized != [0.0, 0.0, 0.0, 1.0]).then_some(normalized),
                scale: (part.scale != [1.0; 3]).then_some(part.scale),
                children: Vec::new(),
            });
            nodes[parent_node].children.push(leaf);
            manifest_parts.push(ExportManifestPart {
                id: part.id.clone(),
                parent_id,
                mesh_id: part.mesh.id.as_str().to_string(),
                material: part.material.name.clone(),
                vertices: part.mesh.vertices.len(),
                triangles: part.mesh.triangles(),
                bounds_min: lo,
                bounds_max: hi,
            });
        }
        let node_json: Vec<Value> = nodes
            .iter()
            .map(|n| {
                let mut obj = serde_json::json!({ "name": n.name });
                if let Some(m) = n.mesh {
                    obj["mesh"] = Value::from(m);
                }
                if let Some(t) = n.translation {
                    obj["translation"] = serde_json::json!(t);
                }
                if let Some(r) = n.rotation {
                    obj["rotation"] = serde_json::json!(r);
                }
                if let Some(s) = n.scale {
                    obj["scale"] = serde_json::json!(s);
                }
                if !n.children.is_empty() {
                    obj["children"] = serde_json::json!(n.children);
                }
                obj
            })
            .collect();
        let material_json: Vec<Value> = materials
            .iter()
            .map(|m| {
                serde_json::json!({
                    "name": m.name,
                    "pbrMetallicRoughness": {
                        "baseColorFactor": m.base_color,
                        "metallicFactor": m.metallic,
                        "roughnessFactor": m.roughness
                    }
                })
            })
            .collect();
        let json = serde_json::json!({
            "asset": { "version": "2.0", "generator": options.generator },
            "scene": 0,
            "scenes": [{ "name": asset_id, "nodes": [0] }],
            "nodes": node_json,
            "meshes": meshes,
            "materials": material_json,
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": buffer_views,
            "accessors": accessors
        });
        let mut json_bytes = serde_json::to_vec(&json).unwrap_or_default();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }
        let bin_len = bin.len();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut bytes = Vec::with_capacity(total);
        bytes.extend_from_slice(b"glTF");
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&(total as u32).to_le_bytes());
        bytes.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"JSON");
        bytes.extend_from_slice(&json_bytes);
        bytes.extend_from_slice(&(bin_len as u32).to_le_bytes());
        bytes.extend_from_slice(b"BIN\0");
        bytes.extend_from_slice(&bin);
        let manifest = ExportManifest {
            schema: "saiakera.glb-export.v1".to_string(),
            version: 1,
            asset_id: asset_id.to_string(),
            units: "m".to_string(),
            axis: "Y-up",
            glb_digest: content_hash(&bytes),
            glb_bytes: bytes.len(),
            parts: manifest_parts,
        };
        Ok(ExportedGlb { bytes, manifest })
    }

    /// Options of [`export_resolved_asset`].
    #[derive(Clone, Debug, Default)]
    pub struct ResolvedExportOptions {
        /// Asset id for the GLB root/manifest; defaults to
        /// `<recipe_id>:<fingerprint-12>` when `None`.
        pub asset_id: Option<String>,
        /// Material applied to every part (recipes carry no materials).
        pub material: ExportMaterial,
        /// Forwarded export options (generator, geometry budget).
        pub export: ExportOptions,
    }
    /// Decomposes a placement affine (`[column][row]` linear part) into
    /// TRS. Shear and mirroring are refused explicitly: they have no
    /// faithful TRS node and silently dropping them would move geometry.
    #[allow(clippy::type_complexity)]
    fn decompose_placement(
        subject: &str,
        part_id: &str,
        linear: &[[f32; 3]; 3],
        translation: &[Meter; 3],
    ) -> Result<([f32; 3], [f32; 4], [f32; 3]), GlbError> {
        let bad = |m: String| GlbError::new(subject, GLB_EXPORT_INVALID, m);
        if linear.iter().flatten().any(|v| !v.is_finite())
            || translation.iter().any(|v| !v.0.is_finite())
        {
            return Err(bad(format!("part {part_id:?} placement is not finite")));
        }
        let cols: [Vec3; 3] = [
            Vec3::new(linear[0][0], linear[0][1], linear[0][2]),
            Vec3::new(linear[1][0], linear[1][1], linear[1][2]),
            Vec3::new(linear[2][0], linear[2][1], linear[2][2]),
        ];
        let scales: [f32; 3] = [cols[0].length(), cols[1].length(), cols[2].length()];
        if scales.iter().any(|s| *s < 1e-6) {
            return Err(bad(format!(
                "part {part_id:?} placement has a degenerate axis"
            )));
        }
        let rot_cols: [Vec3; 3] = [
            cols[0] / scales[0],
            cols[1] / scales[1],
            cols[2] / scales[2],
        ];
        let tol = 1e-3;
        for a in 0..3 {
            for b in a + 1..3 {
                if rot_cols[a].dot(rot_cols[b]).abs() > tol {
                    return Err(bad(format!(
                        "part {part_id:?} placement shears (axes {a}/{b} not orthogonal); glTF TRS cannot represent it"
                    )));
                }
            }
        }
        let det = Mat3::from_cols(rot_cols[0], rot_cols[1], rot_cols[2]).determinant();
        if (det - 1.0).abs() > tol {
            return Err(bad(format!(
                "part {part_id:?} placement mirrors or degenerates (det {det}); refusing to flip winding silently"
            )));
        }
        let quat = glam::Quat::from_mat3(&Mat3::from_cols(rot_cols[0], rot_cols[1], rot_cols[2]));
        let q = quat.normalize().to_array();
        Ok((
            [translation[0].0, translation[1].0, translation[2].0],
            q,
            scales,
        ))
    }

    /// Exports a resolved procedural asset (SAI-071) to GLB: every part
    /// keeps its hierarchical id, semantic placement and canonical
    /// mesh; the shared `options.material` is applied because recipes
    /// declare no materials. Anchors are not GLB nodes; they remain
    /// in the SAI-071 resolution (the GLB is a static interchange copy).
    pub fn export_resolved_asset(
        asset: &crate::procedural::ResolvedAsset,
        options: &ResolvedExportOptions,
    ) -> Result<ExportedGlb, GlbError> {
        let asset_id = options.asset_id.clone().unwrap_or_else(|| {
            format!("{}:{}", asset.recipe_id, &asset.fingerprint.as_str()[..12])
        });
        let mut parts = Vec::with_capacity(asset.parts.len());
        for part in &asset.parts {
            let (translation, rotation, scale) = decompose_placement(
                &asset_id,
                &part.id,
                &part.placement_linear,
                &part.placement_translation,
            )?;
            parts.push(ExportPart {
                id: part.id.clone(),
                mesh: part.mesh.clone(),
                material: options.material.clone(),
                translation,
                rotation_xyzw: rotation,
                scale,
            });
        }
        export_glb_parts(&asset_id, &parts, &options.export)
    }

    /// License claim of one external pack entry (SAI-081, AC2).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum PackLicense {
        /// CC0 1.0 — redistribution allowed, no attribution owed.
        Cc0,
        /// CC BY — redistribution allowed with the recorded attribution.
        CcBy,
        /// MIT.
        Mit,
        /// Apache-2.0.
        Apache2,
        /// No license pinned for this file.
        Unknown,
        /// Redistribution is not assumed granted (e.g. Mixamo terms);
        /// always refused, no policy override exists for it.
        NonRedistributable,
    }
    impl PackLicense {
        /// Stable wire name of the license claim.
        pub fn as_str(self) -> &'static str {
            match self {
                Self::Cc0 => "cc0",
                Self::CcBy => "cc_by",
                Self::Mit => "mit",
                Self::Apache2 => "apache_2",
                Self::Unknown => "unknown",
                Self::NonRedistributable => "non_redistributable",
            }
        }
    }
    impl fmt::Display for PackLicense {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.as_str())
        }
    }

    /// One pinned external asset-pack entry: local path, content digest
    /// and per-file license. Nothing is downloaded: bytes, when checked,
    /// come from the caller's local pack directory.
    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct PackEntry {
        /// Pack-relative local path (validated by [`validate_pack_path`]).
        pub path: String,
        /// Blake3 hex digest (64 lower hex) of the exact file bytes.
        pub digest: String,
        /// Per-file license claim.
        pub license: PackLicense,
        /// Declaring source (e.g. `quaternius`, `polyhaven`, `kenney`).
        pub source: String,
        /// Attribution text; required for `cc_by`, surfaced otherwise.
        pub attribution: Option<String>,
    }

    /// Admission policy of a pack (see [`validate_pack`]).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PackPolicy {
        /// Admit `unknown` licenses, recording an explicit warning each.
        /// Default false: an unpinned license is a refusal, not a guess.
        pub allow_unknown_license: bool,
    }

    /// Outcome of an admitted pack: counts plus every warning and
    /// attribution the policy surfaced (nothing is admitted silently).
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct PackReport {
        /// Admitted entries.
        pub entries: usize,
        /// Human-readable warnings (e.g. unknown license admitted by override).
        pub warnings: Vec<String>,
        /// Attribution lines (`<path> (<source>, <license>): <text>`).
        pub attributions: Vec<String>,
    }

    fn is_mixamo_source(source: &str) -> bool {
        source.to_ascii_lowercase().contains("mixamo")
    }

    /// Validates pack provenance without touching file contents:
    /// paths, digest format, duplicates, source/license rules.
    /// Refused (stable codes, no partial report): traversal paths;
    /// malformed or duplicate entries; Mixamo-sourced or
    /// `non_redistributable` entries always (no override); `unknown`
    /// license unless `policy.allow_unknown_license`; `cc_by` without
    /// attribution text.
    pub fn validate_pack(
        subject: &str,
        entries: &[PackEntry],
        policy: &PackPolicy,
    ) -> Result<PackReport, GlbError> {
        let mut report = PackReport {
            entries: entries.len(),
            warnings: Vec::new(),
            attributions: Vec::new(),
        };
        let mut seen_paths: BTreeSet<&str> = BTreeSet::new();
        for entry in entries {
            validate_pack_path(subject, &entry.path)?;
            if !seen_paths.insert(entry.path.as_str()) {
                return Err(GlbError::new(
                    subject,
                    GLB_PACK_INVALID,
                    format!("duplicate pack path {:?}", entry.path),
                ));
            }
            let digest_ok = entry.digest.len() == 64
                && entry
                    .digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !digest_ok {
                return Err(GlbError::new(
                    subject,
                    GLB_PACK_INVALID,
                    format!(
                        "pack entry {:?} digest is not 64 lower-hex blake3: {:?}",
                        entry.path, entry.digest
                    ),
                ));
            }
            if entry.source.trim().is_empty() {
                return Err(GlbError::new(
                    subject,
                    GLB_PACK_INVALID,
                    format!("pack entry {:?} declares no source", entry.path),
                ));
            }
            if is_mixamo_source(&entry.source) || entry.license == PackLicense::NonRedistributable {
                return Err(GlbError::new(
                    subject,
                    GLB_LICENSE,
                    format!(
                        "pack entry {:?} from {:?} is not admitted for redistribution (license {}); Saiakera never assumes Mixamo-style redistribution rights",
                        entry.path, entry.source, entry.license
                    ),
                ));
            }
            match entry.license {
                PackLicense::Unknown => {
                    if !policy.allow_unknown_license {
                        return Err(GlbError::new(
                            subject,
                            GLB_LICENSE,
                            format!(
                                "pack entry {:?} pins no license (unknown); refused by default — admit it only with an explicit allow_unknown_license override",
                                entry.path
                            ),
                        ));
                    }
                    report.warnings.push(format!(
                        "{}: license unknown, admitted only by explicit policy override",
                        entry.path
                    ));
                }
                PackLicense::CcBy => {
                    let text = entry.attribution.as_deref().map(str::trim).unwrap_or("");
                    if text.is_empty() {
                        return Err(GlbError::new(
                            subject,
                            GLB_LICENSE,
                            format!(
                                "pack entry {:?} is cc_by but pins no attribution text",
                                entry.path
                            ),
                        ));
                    }
                    report.attributions.push(format!(
                        "{} ({}, {}): {}",
                        entry.path, entry.source, entry.license, text
                    ));
                }
                PackLicense::Cc0 | PackLicense::Mit | PackLicense::Apache2 => {
                    if let Some(text) = entry
                        .attribution
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                    {
                        report.attributions.push(format!(
                            "{} ({}, {}): {}",
                            entry.path, entry.source, entry.license, text
                        ));
                    }
                }
                PackLicense::NonRedistributable => unreachable!("refused above"),
            }
        }
        Ok(report)
    }

    /// Validates a pack with its bytes: [`validate_pack`] plus a blake3
    /// digest check per entry. Bytes are caller-supplied local content;
    /// a mismatch is a refusal naming the entry, and no entry is
    /// reported admitted.
    pub fn verify_pack_bytes(
        subject: &str,
        entries: &[PackEntry],
        contents: &[(String, Vec<u8>)],
        policy: &PackPolicy,
    ) -> Result<PackReport, GlbError> {
        let report = validate_pack(subject, entries, policy)?;
        for entry in entries {
            let Some((_, bytes)) = contents.iter().find(|(p, _)| p == &entry.path) else {
                return Err(GlbError::new(
                    subject,
                    GLB_PACK_INVALID,
                    format!(
                        "pack entry {:?} has no supplied bytes to digest-check",
                        entry.path
                    ),
                ));
            };
            let actual = content_hash(bytes);
            if actual != entry.digest {
                return Err(GlbError::new(
                    subject,
                    GLB_PACK_INVALID,
                    format!(
                        "pack entry {:?} digest mismatch: pinned {} but content hashes {}",
                        entry.path, entry.digest, actual
                    ),
                ));
            }
        }
        Ok(report)
    }
}

#[cfg(feature = "glb-interop")]
pub use interop::{
    CanonicalImportOptions, ExportManifest, ExportManifestPart, ExportMaterial, ExportOptions,
    ExportPart, ExportedGlb, ImportedAsset, ImportedPart, PackEntry, PackLicense, PackPolicy,
    PackReport, ResolvedExportOptions, export_glb_parts, export_resolved_asset, import_canonical,
    import_canonical_under, load_glb_under, validate_pack, validate_pack_path, verify_pack_bytes,
};

/// Minimal GLB writer for tests (SAI-026): one box per mesh, a shared opaque material and `mutate` over the declared JSON to
/// fabricate corrupt, external or over-budget resources without touching BIN bytes. No downloads nor external assets.
#[cfg(any(test, feature = "test-support"))]
pub fn write_test_glb(
    boxes: &[([f32; 3], [f32; 3])],
    node_translations: &[[f32; 3]],
    mutate: &dyn Fn(&mut Value),
) -> Vec<u8> {
    const INDICES: [u16; 36] = [
        0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 3, 2, 6, 3, 6, 7, 0, 3, 7, 0, 7, 4,
        1, 5, 6, 1, 6, 2,
    ];
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    let mut meshes = Vec::new();
    for &(min, max) in boxes {
        let corners = [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ];
        let pos_offset = bin.len();
        for corner in corners {
            for v in corner {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let idx_offset = bin.len();
        for i in INDICES {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let pos_view = buffer_views.len();
        buffer_views.push(serde_json::json!({
            "buffer": 0, "byteOffset": pos_offset, "byteLength": 8 * 12
        }));
        let idx_view = buffer_views.len();
        buffer_views.push(serde_json::json!({
            "buffer": 0, "byteOffset": idx_offset, "byteLength": 36 * 2
        }));
        let pos_acc = accessors.len();
        accessors.push(serde_json::json!({
            "bufferView": pos_view, "componentType": 5126, "count": 8,
            "type": "VEC3", "min": min, "max": max
        }));
        let idx_acc = accessors.len();
        accessors.push(serde_json::json!({
            "bufferView": idx_view, "componentType": 5123, "count": 36,
            "type": "SCALAR"
        }));
        meshes.push(serde_json::json!({
            "primitives": [{
                "attributes": { "POSITION": pos_acc },
                "indices": idx_acc,
                "material": 0
            }]
        }));
    }
    let nodes: Vec<Value> = boxes
        .iter()
        .enumerate()
        .map(|(i, _)| {
            serde_json::json!({
                "mesh": i,
                "translation": node_translations.get(i).copied().unwrap_or([0.0; 3])
            })
        })
        .collect();
    let scene_nodes: Vec<usize> = (0..boxes.len()).collect();
    let mut json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": scene_nodes }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": [{ "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.2, 0.1, 1.0] } }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors
    });
    mutate(&mut json);
    let mut json_bytes = serde_json::to_vec(&json).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let bin_len = bin.len();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_len as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\x00");
    out.extend_from_slice(&bin);
    out
}

/// Raw single-primitive GLB writer for SAI-081 fixtures: caller-chosen
/// positions/indices (so corrupt indices and non-finite vertices can be
/// fabricated) plus a JSON `mutate` hook. No downloads, no external assets.
#[cfg(any(test, feature = "test-support"))]
pub fn write_test_glb_raw(
    positions: &[[f32; 3]],
    indices: &[u16],
    mutate: &dyn Fn(&mut Value),
) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    for p in positions {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let idx_offset = bin.len();
    for i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let mut json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": "raw" }],
        "meshes": [{
            "name": "raw_mesh",
            "primitives": [{
                "attributes": { "POSITION": 0 },
                "indices": 1,
                "material": 0
            }]
        }],
        "materials": [{ "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.2, 0.1, 1.0] } }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": positions.len() * 12 },
            { "buffer": 0, "byteOffset": idx_offset, "byteLength": indices.len() * 2 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": positions.len(), "type": "VEC3", "min": lo, "max": hi },
            { "bufferView": 1, "componentType": 5123, "count": indices.len(), "type": "SCALAR" }
        ]
    });
    mutate(&mut json);
    let mut json_bytes = serde_json::to_vec(&json).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let bin_len = bin.len();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_len as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// Marker vertex of the test arm: the end (2, 0, 0) bound to the second joint (index 18 of 19; 24 triangles).
#[cfg(any(test, feature = "test-support"))]
pub const ARM_TIP_VERTEX: usize = 18;

/// GLB writer of the articulated test arm (SAI-027): two box segments along +X with a two-joint skin (shoulder at the origin,
/// elbow at x=1), each segment weighted to its joint, and a clip with Z rotations of shoulder and elbow. `keys` are
/// (instant, degrees over Z) with the same instants in both channels. Extra parameters fabricate the error resources:
/// unsupported interpolation, `weights` channel, unnormalized weights or joint outside the list.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::too_many_arguments)]
pub fn write_test_glb_arm(
    shoulder: &[(f32, f32)],
    elbow: &[(f32, f32)],
    interpolation: &str,
    extra_weights_channel: bool,
    weight_scale: f32,
    joint_override: Option<u8>,
) -> Vec<u8> {
    const INDICES: [u16; 36] = [
        0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 3, 2, 6, 3, 6, 7, 0, 3, 7, 0, 7, 4,
        1, 5, 6, 1, 6, 2,
    ];
    fn corners(min: [f32; 3], max: [f32; 3]) -> [[f32; 3]; 8] {
        [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ]
    }
    fn quat_z(degrees: f32) -> [f32; 4] {
        let half = (degrees * std::f32::consts::PI / 180.0) * 0.5;
        [0.0, 0.0, half.sin(), half.cos()]
    }
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    // Block aligned to 4 with its bufferView and accessor already written.
    fn block(
        bin: &mut Vec<u8>,
        views: &mut Vec<Value>,
        accs: &mut Vec<Value>,
        bytes: &[u8],
        component: u64,
        count: usize,
        ty: &str,
        minmax: Option<([f32; 4], [f32; 4])>,
    ) -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let offset = bin.len();
        bin.extend_from_slice(bytes);
        let view = views.len();
        views.push(serde_json::json!({
            "buffer": 0, "byteOffset": offset, "byteLength": bytes.len()
        }));
        let acc = accs.len();
        let mut accessor = serde_json::json!({
            "bufferView": view, "componentType": component, "count": count, "type": ty
        });
        if let Some((lo, hi)) = minmax {
            let n = match ty {
                "VEC3" => 3,
                "VEC4" => 4,
                _ => 1,
            };
            accessor["min"] = serde_json::json!(lo[..n].to_vec());
            accessor["max"] = serde_json::json!(hi[..n].to_vec());
        }
        accs.push(accessor);
        acc
    }
    fn f32_bytes(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    // Positions: two boxes plus the central line (origin, elbow, end).
    let mut verts: Vec<[f32; 3]> = Vec::new();
    verts.extend(corners([0.0, -0.05, -0.05], [1.0, 0.05, 0.05]));
    verts.extend(corners([1.0, -0.05, -0.05], [2.0, 0.05, 0.05]));
    verts.extend([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]);
    let lo = [0.0f32, -0.05, -0.05, 0.0];
    let hi = [2.0f32, 0.05, 0.05, 0.0];
    let pos_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&verts.concat()),
        5126,
        verts.len(),
        "VEC3",
        Some((lo, hi)),
    );
    // JOINTS_0 / WEIGHTS_0: segment 1 to the shoulder, segment 2 to the elbow.
    let mut joint_bytes: Vec<u8> = Vec::new();
    let mut weight_values: Vec<f32> = Vec::new();
    for i in 0..verts.len() {
        // Upper segment and the central line to the elbow go to the shoulder; the rest (forearm and end) goes to the elbow.
        let upper = i < 8 || i == 16 || i == 17;
        let joint = joint_override.unwrap_or(if upper { 0 } else { 1 });
        joint_bytes.extend_from_slice(&[joint, 0, 0, 0]);
        // The active weight goes in the first component, next to its joint in JOINTS_0 (0 at the shoulder, 1 at the elbow).
        let w = [weight_scale, 0.0, 0.0, 0.0];
        weight_values.extend_from_slice(&w);
    }
    let joint_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &joint_bytes,
        5121,
        verts.len(),
        "VEC4",
        None,
    );
    let w_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&weight_values),
        5126,
        verts.len(),
        "VEC4",
        None,
    );
    // Indices of the two boxes (the central line is not drawn).
    let mut indices: Vec<u16> = INDICES.to_vec();
    indices.extend(INDICES.iter().map(|i| i + 8));
    let idx_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &indices
            .iter()
            .flat_map(|i| i.to_le_bytes())
            .collect::<Vec<_>>(),
        5123,
        indices.len(),
        "SCALAR",
        None,
    );
    // Bind inverses: identity and translation (-1, 0, 0), in column-major as the MAT4 format mandates.
    let ibm: [f32; 32] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0,
    ];
    let ibm_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&ibm),
        5126,
        2,
        "MAT4",
        None,
    );
    // Clip: shared times and two rotation outputs.
    let times: Vec<f32> = elbow.iter().map(|k| k.0).collect();
    let time_acc = block(
        &mut bin,
        &mut buffer_views,
        &mut accessors,
        &f32_bytes(&times),
        5126,
        times.len(),
        "SCALAR",
        Some((
            [times[0], 0.0, 0.0, 0.0],
            [*times.last().unwrap(), 0.0, 0.0, 0.0],
        )),
    );
    let rot_block = |bin: &mut Vec<u8>,
                     views: &mut Vec<Value>,
                     accs: &mut Vec<Value>,
                     keys: &[(f32, f32)]|
     -> usize {
        let mut quats: Vec<[f32; 4]> = keys.iter().map(|k| quat_z(k.1)).collect();
        if interpolation == "CUBICSPLINE" {
            quats = quats.iter().flat_map(|q| [*q, *q, *q]).collect::<Vec<_>>();
        }
        let flat: Vec<f32> = quats.concat();
        let mn = [
            flat.iter().step_by(4).fold(f32::INFINITY, |a, v| a.min(*v)),
            flat.iter()
                .skip(1)
                .step_by(4)
                .fold(f32::INFINITY, |a, v| a.min(*v)),
            flat.iter()
                .skip(2)
                .step_by(4)
                .fold(f32::INFINITY, |a, v| a.min(*v)),
            flat.iter()
                .skip(3)
                .step_by(4)
                .fold(f32::INFINITY, |a, v| a.min(*v)),
        ];
        let mx = [
            flat.iter()
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
            flat.iter()
                .skip(1)
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
            flat.iter()
                .skip(2)
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
            flat.iter()
                .skip(3)
                .step_by(4)
                .fold(f32::NEG_INFINITY, |a, v| a.max(*v)),
        ];
        block(
            bin,
            views,
            accs,
            &f32_bytes(&flat),
            5126,
            quats.len(),
            "VEC4",
            Some((mn, mx)),
        )
    };
    let shoulder_acc = rot_block(&mut bin, &mut buffer_views, &mut accessors, shoulder);
    let elbow_acc = rot_block(&mut bin, &mut buffer_views, &mut accessors, elbow);
    let mut channels = serde_json::json!([
        { "sampler": 0, "target": { "node": 0, "path": "rotation" } },
        { "sampler": 1, "target": { "node": 1, "path": "rotation" } }
    ]);
    let mut samplers = serde_json::json!([
        { "input": time_acc, "output": shoulder_acc, "interpolation": interpolation },
        { "input": time_acc, "output": elbow_acc, "interpolation": interpolation }
    ]);
    if extra_weights_channel {
        let wout = block(
            &mut bin,
            &mut buffer_views,
            &mut accessors,
            &f32_bytes(&vec![0.0; times.len()]),
            5126,
            times.len(),
            "SCALAR",
            Some(([0.0; 4], [0.0; 4])),
        );
        channels
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({ "sampler": 2, "target": { "node": 2, "path": "weights" } }));
        samplers.as_array_mut().unwrap().push(
            serde_json::json!({ "input": time_acc, "output": wout, "interpolation": "LINEAR" }),
        );
    }
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0, 2] }],
        "nodes": [
            { "translation": [0.0, 0.0, 0.0], "children": [1] },
            { "translation": [1.0, 0.0, 0.0] },
            { "mesh": 0, "skin": 0 }
        ],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": pos_acc, "JOINTS_0": joint_acc, "WEIGHTS_0": w_acc },
            "indices": idx_acc,
            "material": 0
        }] }],
        "skins": [{ "joints": [0, 1], "inverseBindMatrices": ibm_acc, "skeleton": 0 }],
        "animations": [{ "channels": channels, "samplers": samplers }],
        "materials": [{ "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.2, 0.1, 1.0] } }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors
    });
    let mut json_bytes = serde_json::to_vec(&json).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let bin_len = bin.len();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_len as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\x00");
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_boxes_glb() -> Vec<u8> {
        write_test_glb(
            &[
                ([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0]),
                ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            ],
            &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            &|_| {},
        )
    }

    #[test]
    fn two_primitives_measured_as_set_with_node_translation() {
        let bytes = two_boxes_glb();
        let g = load_glb_bytes("carro", "carro.glb", &bytes, &GlbBudget::default()).unwrap();
        assert_eq!(g.primitives.len(), 2);
        assert_eq!(g.vertices, 16);
        assert_eq!(g.triangles, 24);
        assert_eq!(g.min, Vec3::new(-1.0, 0.0, -1.0));
        assert_eq!(
            g.max,
            Vec3::new(11.0, 1.0, 1.0),
            "la segunda caja va traslada +10 en X"
        );
        assert_eq!(g.resource.path, "carro.glb");
        assert_eq!(g.resource.hash, content_hash(&bytes));
        assert_eq!(g.resource.bytes, bytes.len());
    }

    #[test]
    fn corrupt_non_glb_and_truncated() {
        let budget = GlbBudget::default();
        let texto = load_glb_bytes(
            "carro",
            "carro.glb",
            b"{ \"asset\": {\"version\": \"2.0\"} }",
            &budget,
        )
        .unwrap_err();
        assert_eq!(texto.code, GLB_CORRUPT);
        assert_eq!(texto.subject, "carro");
        let mut truncado = two_boxes_glb();
        truncado.truncate(truncado.len() - 10);
        let corte = load_glb_bytes("carro", "carro.glb", &truncado, &budget).unwrap_err();
        assert_eq!(corte.code, GLB_CORRUPT);
        assert!(corte.to_string().contains("carro"));
    }

    #[test]
    fn external_buffer_and_image_no_downloads() {
        let budget = GlbBudget::default();
        let buffer = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["buffers"][0]["uri"] = Value::String("externo.bin".into())
        });
        let e = load_glb_bytes("carro", "carro.glb", &buffer, &budget).unwrap_err();
        assert_eq!(e.code, GLB_EXTERNAL);
        assert!(e.message.contains("externo.bin"));
        let imagen = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["images"] = serde_json::json!([{ "uri": "foto.png" }])
        });
        let e = load_glb_bytes("carro", "carro.glb", &imagen, &budget).unwrap_err();
        assert_eq!(e.code, GLB_EXTERNAL);
        assert!(e.message.contains("foto.png"));
    }

    #[test]
    fn budget_over_declared_and_over_read() {
        // Impossible declared POSITION count: rejected before parsing.
        let forjado = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["accessors"][0]["count"] = Value::from(999_999)
        });
        let e = load_glb_bytes("carro", "carro.glb", &forjado, &GlbBudget::default()).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert!(e.message.contains("999999") || e.message.contains("vertices"));
        // Tiny budget over a valid GLB.
        let mini = GlbBudget {
            max_vertices: 2,
            ..GlbBudget::default()
        };
        let e = load_glb_bytes("carro", "carro.glb", &two_boxes_glb(), &mini).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert_eq!(e.subject, "carro");
    }

    #[test]
    fn non_opaque_is_unsupported() {
        let bytes = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["materials"][0]["alphaMode"] = Value::String("BLEND".into())
        });
        let e = load_glb_bytes("carro", "carro.glb", &bytes, &GlbBudget::default()).unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("BLEND"));
    }

    #[test]
    fn loader_path_rejects_uri_gltf_and_missing() {
        let budget = GlbBudget::default();
        let uri = load_glb_path("carro", "https://ejemplo.test/carro.glb", &budget).unwrap_err();
        assert_eq!(uri.code, GLB_EXTERNAL);
        let gltf = load_glb_path("carro", "carro.gltf", &budget).unwrap_err();
        assert_eq!(gltf.code, GLB_CORRUPT);
        let ausente = load_glb_path("carro", "/no/existe/carro.glb", &budget).unwrap_err();
        assert_eq!(ausente.code, GLB_IO);
        assert_eq!(ausente.subject, "carro");
    }

    // --- SAI-027: articulated pose over the test arm ---

    /// Declared tolerance of the marker against analytic forward kinematics of the tests, in meters.
    const POSE_TOL: f32 = 1e-4;
    const HOMBRO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 0.0), (2.0, 90.0)];
    const CODO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 90.0), (2.0, 90.0)];

    fn arm_fixture(interpolation: &str) -> GlbGeometry {
        let bytes = write_test_glb_arm(&HOMBRO, &CODO, interpolation, false, 1.0, None);
        load_glb_bytes(
            "arm_fixture",
            "arm_fixture.glb",
            &bytes,
            &GlbBudget::default(),
        )
        .unwrap()
    }

    /// Angle (degrees) by hand linear interpolation of the keyframes.
    fn fk_angle(keys: &[(f32, f32)], t: f32) -> f32 {
        if t <= keys[0].0 {
            return keys[0].1;
        }
        for w in keys.windows(2) {
            if t <= w[1].0 {
                let u = (t - w[0].0) / (w[1].0 - w[0].0);
                return w[0].1 + (w[1].1 - w[0].1) * u;
            }
        }
        keys.last().unwrap().1
    }

    /// End (2, 0, 0) by hand forward kinematics: shoulder over +X, elbow adding its Z twist.
    fn fk_end(shoulder_degrees: f32, elbow_degrees: f32) -> Vec3 {
        let s = shoulder_degrees.to_radians();
        let e = elbow_degrees.to_radians();
        Vec3::new(s.cos() + (s + e).cos(), s.sin() + (s + e).sin(), 0.0)
    }

    fn fk_elbow(shoulder_degrees: f32) -> Vec3 {
        let s = shoulder_degrees.to_radians();
        Vec3::new(s.cos(), s.sin(), 0.0)
    }

    fn close_pose(current: Vec3, expected: Vec3, que: &str) {
        let d = current.distance(expected);
        assert!(
            d < POSE_TOL,
            "{que}: {current:?} lejos de la referencia {expected:?} (d={d}, tol={POSE_TOL})"
        );
    }

    #[test]
    fn ac1_start_mid_and_end_marker_follows_clip() {
        let g = arm_fixture("LINEAR");
        // Rest = bind: box of 0..2 in X and ±0.05 in Y/Z.
        assert_eq!(g.vertices, 19);
        assert_eq!(g.triangles, 24);
        assert_eq!(g.primitives.len(), 1);
        close_pose(g.min, Vec3::new(0.0, -0.05, -0.05), "reposo min");
        close_pose(g.max, Vec3::new(2.0, 0.05, 0.05), "reposo max");
        let mut poses = Vec::new();
        for t in [0.0f32, 1.0, 2.0] {
            let pose = g.pose_at(Some(0), t).unwrap();
            close_pose(
                pose.vertex_positions[ARM_TIP_VERTEX],
                fk_end(fk_angle(&HOMBRO, t), fk_angle(&CODO, t)),
                "extremidad",
            );
            close_pose(
                pose.joint_positions[0][1],
                fk_elbow(fk_angle(&HOMBRO, t)),
                "codo",
            );
            close_pose(pose.joint_positions[0][0], Vec3::ZERO, "hombro");
            assert_eq!(pose.vertices, 19);
            assert_eq!(pose.triangles, 24);
            assert_eq!(pose.primitives.len(), 1);
            poses.push(pose);
        }
        // Values known by hand: (2,0) → (1,1) → (-1,1).
        close_pose(
            poses[0].vertex_positions[ARM_TIP_VERTEX],
            Vec3::new(2.0, 0.0, 0.0),
            "t=0",
        );
        close_pose(
            poses[1].vertex_positions[ARM_TIP_VERTEX],
            Vec3::new(1.0, 1.0, 0.0),
            "t=T/2",
        );
        close_pose(
            poses[2].vertex_positions[ARM_TIP_VERTEX],
            Vec3::new(-1.0, 1.0, 0.0),
            "t=T",
        );
        // The mask follows the pose: the forearm folds back and the envelope loses
        // reach in X and gains height in Y.
        assert!(poses[0].max.x > 1.9, "reposo max.x {}", poses[0].max.x);
        assert!(
            poses[2].max.x < poses[0].max.x - 1.0,
            "end max.x {} did not fold back from {}",
            poses[2].max.x,
            poses[0].max.x
        );
        assert!(
            poses[2].max.y > poses[0].max.y + 0.5,
            "end max.y {} did not rise from {}",
            poses[2].max.y,
            poses[0].max.y
        );
    }

    #[test]
    fn ac1_intermediate_segments_linear_step_and_clamp() {
        let g = arm_fixture("LINEAR");
        for t in [0.5f32, 1.5] {
            let pose = g.pose_at(Some(0), t).unwrap();
            close_pose(
                pose.vertex_positions[ARM_TIP_VERTEX],
                fk_end(fk_angle(&HOMBRO, t), fk_angle(&CODO, t)),
                "segmento",
            );
        }
        // Beyond the end it clamps to the last keyframe, with no error.
        let largo = g.pose_at(Some(0), 99.0).unwrap();
        let fin = g.pose_at(Some(0), 2.0).unwrap();
        assert_eq!(
            largo.vertex_positions[ARM_TIP_VERTEX],
            fin.vertex_positions[ARM_TIP_VERTEX]
        );
        // STEP keeps the previous keyframe until the next.
        let step = arm_fixture("STEP");
        let antes = step.pose_at(Some(0), 0.5).unwrap();
        let inicio = step.pose_at(Some(0), 0.0).unwrap();
        assert_eq!(
            antes.vertex_positions[ARM_TIP_VERTEX],
            inicio.vertex_positions[ARM_TIP_VERTEX]
        );
        let casi = step.pose_at(Some(0), 1.999).unwrap();
        close_pose(
            casi.vertex_positions[ARM_TIP_VERTEX],
            fk_end(0.0, 90.0),
            "step antes del salto",
        );
    }

    #[test]
    fn ac2_skip_rewind_and_replay_give_same_pose_bit_by_bit() {
        let g = arm_fixture("LINEAR");
        let mut vistas: Vec<(f32, PoseSample)> = Vec::new();
        for t in [0.0f32, 2.0, 1.0, 0.0, 1.5, 0.5, 2.0, 1.0, 0.25, 2.0, 0.0] {
            vistas.push((t, g.pose_at(Some(0), t).unwrap()));
        }
        for t in [0.0f32, 0.5, 1.0, 1.5, 2.0] {
            vistas.push((t, g.pose_at(Some(0), t).unwrap()));
        }
        for (t, pose) in &vistas {
            let de_nuevo = g.pose_at(Some(0), *t).unwrap();
            assert_eq!(pose.vertex_positions, de_nuevo.vertex_positions, "t={t}");
            assert_eq!(pose.joint_positions, de_nuevo.joint_positions, "t={t}");
            assert_eq!(pose.content_hash, de_nuevo.content_hash, "t={t}");
            assert_eq!(pose.vertices, g.vertices);
            assert_eq!(pose.triangles, g.triangles);
            assert_eq!(pose.primitives.len(), g.primitives.len());
        }
        // Rest and clip at t=0 coincide (initial keyframes are the bind), but clipless certifies no other instants.
        let reposo = g.pose_at(None, 0.0).unwrap();
        let clip0 = g.pose_at(Some(0), 0.0).unwrap();
        close_pose(
            reposo.vertex_positions[ARM_TIP_VERTEX],
            clip0.vertex_positions[ARM_TIP_VERTEX],
            "reposo t=0",
        );
    }

    #[test]
    fn ac2_changing_only_clip_invalidates_posed_view() {
        let original = arm_fixture("LINEAR");
        let variante_bytes = write_test_glb_arm(
            &HOMBRO,
            &[(0.0, 0.0), (1.0, 90.0), (2.0, 45.0)],
            "LINEAR",
            false,
            1.0,
            None,
        );
        let variante = load_glb_bytes(
            "arm_fixture",
            "arm_fixture.glb",
            &variante_bytes,
            &GlbBudget::default(),
        )
        .unwrap();
        assert_ne!(original.resource.hash, variante.resource.hash);
        let a = original.pose_at(Some(0), 2.0).unwrap();
        let b = variante.pose_at(Some(0), 2.0).unwrap();
        assert_ne!(
            a.content_hash, b.content_hash,
            "mismo instante, otro clip: otra huella"
        );
        // The variant follows its own analytic reference at t=T.
        close_pose(
            b.vertex_positions[ARM_TIP_VERTEX],
            fk_end(90.0, 45.0),
            "variante t=T",
        );
        // With no t=0 there is no clipless pose; nonexistent clip, named error.
        let sin_clip = original.pose_at(None, 0.5).unwrap_err();
        assert_eq!(sin_clip.code, GLB_UNSUPPORTED);
        assert_eq!(sin_clip.subject, "arm_fixture");
        assert!(sin_clip.message.contains("arm_fixture.glb"));
        assert!(sin_clip.message.contains("hash"));
        let sin_existente = original.pose_at(Some(3), 0.0).unwrap_err();
        assert_eq!(sin_existente.code, GLB_UNSUPPORTED);
        assert!(sin_existente.message.contains("clip 3"));
    }

    #[test]
    fn ac3_unsupported_channel_and_interpolation_name_resource() {
        // CUBICSPLINE loads at rest but certifies no instant.
        let cubic_bytes = write_test_glb_arm(&HOMBRO, &CODO, "CUBICSPLINE", false, 1.0, None);
        let cubic = load_glb_bytes(
            "arm_fixture",
            "arm_fixture.glb",
            &cubic_bytes,
            &GlbBudget::default(),
        )
        .unwrap();
        close_pose(cubic.max, Vec3::new(2.0, 0.05, 0.05), "reposo cubic");
        let e = cubic.pose_at(Some(0), 1.0).unwrap_err();
        assert_eq!(e.subject, "arm_fixture");
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("CUBICSPLINE"), "{}", e.message);
        assert!(
            e.message.contains("animations[0].channels[0]"),
            "{}",
            e.message
        );
        assert!(e.message.contains("arm_fixture.glb"), "{}", e.message);
        assert!(e.to_string().contains("arm_fixture"));
        // Weights channel: rest does not exercise it; sampling the clip does fail.
        let pesos_bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", true, 1.0, None);
        let pesos = load_glb_bytes(
            "arm_fixture",
            "arm_fixture.glb",
            &pesos_bytes,
            &GlbBudget::default(),
        )
        .unwrap();
        let e = pesos.pose_at(Some(0), 1.0).unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("weights"), "{}", e.message);
        assert!(e.message.contains("channels[2]"), "{}", e.message);
        assert!(e.message.contains("arm_fixture.glb"), "{}", e.message);
    }

    #[test]
    fn ac3_invalid_weights_and_joints_rejected_on_load() {
        let unnormalized_bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 0.5, None);
        let e = load_glb_bytes(
            "arm_fixture",
            "arm_fixture.glb",
            &unnormalized_bytes,
            &GlbBudget::default(),
        )
        .unwrap_err();
        assert_eq!(e.code, GLB_CORRUPT);
        assert_eq!(e.subject, "arm_fixture");
        assert!(e.message.contains("WEIGHTS_0"), "{}", e.message);
        assert!(e.message.contains("unnormalized"), "{}", e.message);
        let fuera = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, Some(7));
        let e = load_glb_bytes(
            "arm_fixture",
            "arm_fixture.glb",
            &fuera,
            &GlbBudget::default(),
        )
        .unwrap_err();
        assert_eq!(e.code, GLB_CORRUPT);
        assert!(e.message.contains("JOINTS_0"), "{}", e.message);
        assert!(e.message.contains("joint 7"), "{}", e.message);
    }

    #[test]
    fn clip_budget_over_declared_before_measuring() {
        let bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        // 2 channels × 3 times = 6 declared keyframes.
        let pocos_keys = GlbBudget {
            max_animation_keys: 5,
            ..GlbBudget::default()
        };
        let e = load_glb_bytes("arm_fixture", "arm_fixture.glb", &bytes, &pocos_keys).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert_eq!(e.subject, "arm_fixture");
        assert!(e.message.contains("keyframes"), "{}", e.message);
        let few_channels = GlbBudget {
            max_animation_channels: 1,
            ..GlbBudget::default()
        };
        let e =
            load_glb_bytes("arm_fixture", "arm_fixture.glb", &bytes, &few_channels).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        assert!(e.message.contains("channels"), "{}", e.message);
        // And the SAI-026 geometry budget still comes before measuring.
        let few_vertices = GlbBudget {
            max_vertices: 2,
            ..GlbBudget::default()
        };
        let e =
            load_glb_bytes("arm_fixture", "arm_fixture.glb", &bytes, &few_vertices).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
    }

    // --- SAI-027 at subject level: posed measure ---

    fn arm_subject() -> crate::scene::Subject {
        serde_json::from_str(
            r#"{
              "id": "arm_fixture",
              "shape": { "glb": { "path": "arm_fixture.glb", "fallback_size": [2.0, 0.1, 0.1] } },
              "position": [0, 0, 0],
              "anchor": "bottom"
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn ac1_ac2_subject_pose_follows_clip_and_reproduces() {
        let sujeto = arm_subject();
        let budget = GlbBudget::default();
        // Identity fit (the fallback box is the native envelope): fit(p) = (p.x-1, p.y+0.05, p.z); the marker is
        // the elbow, last joint of the skin.
        let m0 = sujeto
            .measure_with_glb_at_time(
                &write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None),
                &budget,
                Some(0),
                0.0,
            )
            .unwrap();
        assert_eq!(m0.time, 0.0);
        assert_eq!(m0.clip, Some(0));
        close_pose(
            m0.marker.unwrap(),
            Vec3::new(0.0, 0.05, 0.0),
            "marcador t=0",
        );
        assert_eq!(m0.joint_positions.len(), 2);
        close_pose(
            m0.joint_positions[0],
            Vec3::new(-1.0, 0.05, 0.0),
            "hombro mundo",
        );
        close_pose(
            Vec3::from_array(m0.measure.world_max),
            Vec3::new(1.0, 0.1, 0.05),
            "envolvente t=0",
        );
        assert_eq!(m0.measure.vertices, 19);
        assert_eq!(m0.measure.triangles, 24);

        let bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        let m2 = sujeto
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 2.0)
            .unwrap();
        close_pose(
            m2.marker.unwrap(),
            Vec3::new(-1.0, 1.05, 0.0),
            "marcador t=T",
        );
        assert!(
            m2.measure.world_max[0] < m0.measure.world_max[0] - 1.0,
            "the envelope did not fold back"
        );
        let m1 = sujeto
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 1.0)
            .unwrap();
        close_pose(
            m1.marker.unwrap(),
            Vec3::new(0.0, 0.05, 0.0),
            "marcador t=T/2",
        );
        assert!(
            m1.measure.world_max[1] > m0.measure.world_max[1] + 0.5,
            "the envelope did not rise mid-clip"
        );
        assert_eq!(m1.measure.vertices, 19);
        assert_eq!(m1.measure.triangles, 24);

        let otra_vez = sujeto
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 1.0)
            .unwrap();
        assert_eq!(otra_vez.measure.fingerprint, m1.measure.fingerprint);
        assert_eq!(otra_vez.marker, m1.marker);
        assert_eq!(otra_vez.joint_positions, m1.joint_positions);
        assert_ne!(m0.measure.fingerprint, m1.measure.fingerprint);
        assert_ne!(m1.measure.fingerprint, m2.measure.fingerprint);

        // Rest and simplified are not the posed view at t=0.
        let reposo = sujeto.measure_with_glb(&bytes, &budget).unwrap();
        assert_ne!(reposo.fingerprint, m0.measure.fingerprint);
        let simple = sujeto
            .measure(crate::scene::SubjectView::Simplified)
            .unwrap();
        assert_ne!(simple.fingerprint, m0.measure.fingerprint);
    }

    #[test]
    fn ac2_changing_only_clip_invalidates_subject_measure() {
        let sujeto = arm_subject();
        let budget = GlbBudget::default();
        let a = sujeto
            .measure_with_glb_at_time(
                &write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None),
                &budget,
                Some(0),
                2.0,
            )
            .unwrap();
        let variante = write_test_glb_arm(
            &HOMBRO,
            &[(0.0, 0.0), (1.0, 90.0), (2.0, 45.0)],
            "LINEAR",
            false,
            1.0,
            None,
        );
        let b = sujeto
            .measure_with_glb_at_time(&variante, &budget, Some(0), 2.0)
            .unwrap();
        assert_ne!(
            a.measure.resource.clone().unwrap().hash,
            b.measure.resource.clone().unwrap().hash
        );
        assert_ne!(a.measure.fingerprint, b.measure.fingerprint);
        // The marker (elbow, governed by the shoulder) coincides; what invalidates the view is the clip content, not the marker.
        close_pose(a.marker.unwrap(), b.marker.unwrap(), "common marker");
    }

    #[test]
    fn ac3_subject_pose_errors_without_approved_measure() {
        let sujeto = arm_subject();
        let budget = GlbBudget::default();
        let cubic = write_test_glb_arm(&HOMBRO, &CODO, "CUBICSPLINE", false, 1.0, None);
        let e = sujeto
            .measure_with_glb_at_time(&cubic, &budget, Some(0), 1.0)
            .unwrap_err();
        assert_eq!(e.subject, "arm_fixture");
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("CUBICSPLINE"), "{}", e.message);
        assert!(e.message.contains("arm_fixture.glb"), "{}", e.message);
        // At rest the same resource is measured, with no certified pose.
        assert!(sujeto.measure_with_glb(&cubic, &budget).is_ok());
        // With no clip there is no instant to certify.
        let bytes = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        let e = sujeto
            .measure_with_glb_at_time(&bytes, &budget, None, 0.5)
            .unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("t=0"), "{}", e.message);
        // A box subject has no resource pose.
        let caja: crate::scene::Subject = serde_json::from_str(
            r#"{ "id": "caja", "shape": { "box": { "size": [1.0, 1.0, 1.0] } },
                 "position": [0, 0, 0] }"#,
        )
        .unwrap();
        let e = caja
            .measure_with_glb_at_time(&bytes, &budget, Some(0), 0.0)
            .unwrap_err();
        assert_eq!(e.code, SUBJECT_INVALID);
        assert_eq!(e.subject, "caja");
    }

    // --- SAI-081: optional interop (feature `glb-interop`) ---

    #[cfg(feature = "glb-interop")]
    fn box_mesh(size: [f32; 3]) -> crate::geometry::Mesh {
        crate::geometry::meshgen::generate(
            &crate::geometry::ShapeDescriptor::Box {
                size: size.map(crate::scene::Meter),
            },
            &crate::geometry::Budget::default(),
        )
        .unwrap()
    }

    #[cfg(feature = "glb-interop")]
    #[test]
    fn canonical_import_two_boxes_deterministic() {
        let bytes = two_boxes_glb();
        let opts = CanonicalImportOptions::default();
        let a =
            import_canonical("carro", "carro.glb", &bytes, &GlbBudget::default(), &opts).unwrap();
        let b =
            import_canonical("carro", "carro.glb", &bytes, &GlbBudget::default(), &opts).unwrap();
        assert_eq!(a, b, "equal bytes import bit-identically");
        assert_eq!(a.parts.len(), 2);
        // Read order is the loader's stack order; both boxes are present.
        let mut dims: Vec<[f32; 3]> = a.parts.iter().map(|p| p.dimensions()).collect();
        dims.sort_by(|x, y| x.partial_cmp(y).unwrap());
        assert_eq!(dims, [[1.0, 1.0, 1.0], [2.0, 1.0, 2.0]]);
        assert_eq!(a.bounds_min, [-1.0, 0.0, -1.0]);
        assert_eq!(a.bounds_max, [11.0, 1.0, 1.0]);
        assert_eq!(a.parts[0].triangles(), 12);
        assert!(a.parts[0].id.starts_with("glb:"));
        assert!(!a.skinned && a.animations == 0);
        a.parts[0]
            .mesh
            .validate(&crate::geometry::Budget::default())
            .unwrap();
    }

    #[cfg(feature = "glb-interop")]
    #[test]
    fn canonical_import_rejection_battery() {
        let opts = CanonicalImportOptions::default();
        let budget = GlbBudget::default();
        // Unsupported extension declared: refused by name.
        let ext = write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
            j["extensionsRequired"] = serde_json::json!(["KHR_draco_mesh_compression"]);
        });
        let e = import_canonical("s", "s.glb", &ext, &budget, &opts).unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("KHR_draco_mesh_compression"), "{e}");
        // Bad index (raw fixture): corrupt, never clamped.
        let bad_idx = write_test_glb_raw(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[0, 1, 99],
            &|_| {},
        );
        let e = import_canonical("s", "s.glb", &bad_idx, &budget, &opts).unwrap_err();
        assert_eq!(e.code, GLB_CORRUPT);
        assert!(e.message.contains("out of bounds"), "{e}");
        // Non-finite vertex.
        let nan = write_test_glb_raw(
            &[[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[0, 1, 2],
            &|_| {},
        );
        let e = import_canonical("s", "s.glb", &nan, &budget, &opts).unwrap_err();
        assert_eq!(e.code, GLB_CORRUPT);
        // Oversized file budget.
        let tiny = GlbBudget {
            max_bytes: 16,
            ..GlbBudget::default()
        };
        let e = import_canonical("s", "s.glb", &two_boxes_glb(), &tiny, &opts).unwrap_err();
        assert_eq!(e.code, GLB_OVER_BUDGET);
        // Geometry budget below the fixture.
        let small = CanonicalImportOptions {
            geometry_budget: crate::geometry::Budget {
                max_triangles: 1,
                max_vertices: 1_000,
                max_total_triangles: 1_000,
            },
            ..CanonicalImportOptions::default()
        };
        let e = import_canonical("s", "s.glb", &two_boxes_glb(), &budget, &small).unwrap_err();
        assert_eq!(
            e.code, GLB_CORRUPT,
            "meshgen budget refusal maps into the import error: {e}"
        );
        // Skinned + animated fixture: static-only refusal is explicit.
        let arm = write_test_glb_arm(&HOMBRO, &CODO, "LINEAR", false, 1.0, None);
        let e = import_canonical("arm", "arm.glb", &arm, &budget, &opts).unwrap_err();
        assert_eq!(e.code, GLB_UNSUPPORTED);
        assert!(e.message.contains("static-only"), "{e}");
    }

    #[cfg(feature = "glb-interop")]
    #[test]
    fn export_sai081_deterministic_roundtrip() {
        let mesh = box_mesh([2.0, 1.0, 1.0]);
        let mut part = ExportPart::new("veh/body", mesh.clone());
        part.translation = [5.0, 0.0, 0.0];
        let opts = ExportOptions::default();
        let a = export_glb_parts("veh", &[part.clone()], &opts).unwrap();
        let b = export_glb_parts("veh", &[part], &opts).unwrap();
        assert_eq!(a.bytes, b.bytes, "export bytes are deterministic");
        assert_eq!(a.manifest.to_bytes(), b.manifest.to_bytes());
        assert_eq!(a.manifest.glb_digest, content_hash(&a.bytes));
        assert_eq!(a.manifest.parts.len(), 1);
        assert_eq!(a.manifest.parts[0].id, "veh/body");
        assert_eq!(a.manifest.parts[0].parent_id, "veh/veh");
        assert_eq!(a.manifest.parts[0].mesh_id, mesh.id.as_str());
        assert_eq!(a.manifest.parts[0].triangles, mesh.triangles());
        // Round-trip: dimensions and vertex positions survive exactly
        // under an identity rotation (f32 positions, u32 indices).
        let imported = import_canonical(
            "veh",
            "veh.glb",
            &a.bytes,
            &GlbBudget::default(),
            &CanonicalImportOptions::default(),
        )
        .unwrap();
        assert_eq!(imported.parts.len(), 1);
        assert_eq!(imported.parts[0].dimensions(), [2.0, 1.0, 1.0]);
        assert_eq!(imported.parts[0].bounds_min, [4.0, -0.5, -0.5]);
        assert_eq!(imported.parts[0].triangles(), mesh.triangles());
        for (got, want) in imported.parts[0].mesh.vertices.iter().zip(&mesh.vertices) {
            assert_eq!(got.position[0], want.position[0] + 5.0);
            assert_eq!(got.position[1], want.position[1]);
            assert_eq!(got.position[2], want.position[2]);
        }
        // Rotation round-trip: 90 degrees about Y swaps X/Z dimensions.
        let s = (std::f32::consts::FRAC_PI_4).sin();
        let c = (std::f32::consts::FRAC_PI_4).cos();
        let mut rotated = ExportPart::new("body", mesh);
        rotated.rotation_xyzw = [0.0, s, 0.0, c];
        let out = export_glb_parts("veh", &[rotated], &opts).unwrap();
        let imported = import_canonical(
            "veh",
            "veh.glb",
            &out.bytes,
            &GlbBudget::default(),
            &CanonicalImportOptions::default(),
        )
        .unwrap();
        let dims = imported.parts[0].dimensions();
        assert!(
            (dims[0] - 1.0).abs() < 1e-4 && (dims[2] - 2.0).abs() < 1e-4,
            "rotated dims {dims:?}"
        );
    }

    #[cfg(feature = "glb-interop")]
    fn manual_resolved_asset(linear: [[f32; 3]; 3]) -> crate::procedural::ResolvedAsset {
        use crate::procedural::{RecipeFingerprint, ResolvedAsset, ResolvedPart};
        ResolvedAsset {
            recipe_id: "test/part".to_string(),
            fingerprint: RecipeFingerprint::new("ab".repeat(32)),
            generator_version: 1,
            recipe_revision: "rev".to_string(),
            seed: 7,
            parameters: Default::default(),
            parts: vec![ResolvedPart {
                id: "veh/body".to_string(),
                actor: "veh".to_string(),
                part: "body".to_string(),
                kind: "shape",
                mesh: box_mesh([1.0, 1.0, 1.0]),
                descriptor: None,
                placement_linear: linear,
                placement_translation: [crate::scene::Meter(0.0); 3],
            }],
            anchors: Vec::new(),
            dependencies: Vec::new(),
        }
    }

    #[cfg(feature = "glb-interop")]
    #[test]
    fn export_resolved_asset_and_placement_refusals() {
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let asset = manual_resolved_asset(identity);
        let out = export_resolved_asset(&asset, &ResolvedExportOptions::default()).unwrap();
        assert_eq!(out.manifest.parts[0].id, "veh/body");
        assert!(out.manifest.asset_id.starts_with("test/part:"));
        // Shear and mirroring placements are refused, never approximated.
        let shear = manual_resolved_asset([[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let e = export_resolved_asset(&shear, &ResolvedExportOptions::default()).unwrap_err();
        assert_eq!(e.code, GLB_EXPORT_INVALID);
        assert!(e.message.contains("shear"), "{e}");
        let mirror = manual_resolved_asset([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let e = export_resolved_asset(&mirror, &ResolvedExportOptions::default()).unwrap_err();
        assert_eq!(e.code, GLB_EXPORT_INVALID);
        assert!(e.message.contains("mirror"), "{e}");
        // Duplicate and malformed part ids, invalid material.
        let mesh = box_mesh([1.0, 1.0, 1.0]);
        let dup = vec![
            ExportPart::new("a", mesh.clone()),
            ExportPart::new("a", mesh.clone()),
        ];
        let e = export_glb_parts("x", &dup, &ExportOptions::default()).unwrap_err();
        assert_eq!(e.code, GLB_EXPORT_INVALID);
        let mut bad_mat = ExportPart::new("a", mesh);
        bad_mat.material.base_color = [2.0, 0.0, 0.0, 1.0];
        let e = export_glb_parts("x", &[bad_mat], &ExportOptions::default()).unwrap_err();
        assert_eq!(e.code, GLB_EXPORT_INVALID);
    }

    #[cfg(feature = "glb-interop")]
    #[test]
    fn pack_provenance_battery() {
        let digest = "a".repeat(64);
        let entry =
            |path: &str, license: PackLicense, source: &str, attribution: Option<&str>| PackEntry {
                path: path.to_string(),
                digest: digest.clone(),
                license,
                source: source.to_string(),
                attribution: attribution.map(str::to_string),
            };
        let policy = PackPolicy::default();
        let ok = validate_pack(
            "pack",
            &[entry("props/bench.glb", PackLicense::Cc0, "kenney", None)],
            &policy,
        )
        .unwrap();
        assert_eq!(ok.entries, 1);
        assert!(ok.warnings.is_empty());
        // Unknown license: refused by default, admitted only loudly.
        let e = validate_pack(
            "pack",
            &[entry("a.glb", PackLicense::Unknown, "somewhere", None)],
            &policy,
        )
        .unwrap_err();
        assert_eq!(e.code, GLB_LICENSE);
        let loud = PackPolicy {
            allow_unknown_license: true,
        };
        let report = validate_pack(
            "pack",
            &[entry("a.glb", PackLicense::Unknown, "somewhere", None)],
            &loud,
        )
        .unwrap();
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("unknown"));
        // Mixamo and non-redistributable: refused even with the override.
        for refused in [
            entry("a.glb", PackLicense::Cc0, "Mixamo", None),
            entry("a.glb", PackLicense::NonRedistributable, "somewhere", None),
        ] {
            let e = validate_pack("pack", &[refused], &loud).unwrap_err();
            assert_eq!(e.code, GLB_LICENSE);
        }
        // CC-BY needs attribution, which is then surfaced verbatim.
        let e = validate_pack(
            "pack",
            &[entry("a.glb", PackLicense::CcBy, "polyhaven", None)],
            &policy,
        )
        .unwrap_err();
        assert_eq!(e.code, GLB_LICENSE);
        let report = validate_pack(
            "pack",
            &[entry(
                "a.glb",
                PackLicense::CcBy,
                "polyhaven",
                Some("Poly Haven"),
            )],
            &policy,
        )
        .unwrap();
        assert!(report.attributions.iter().any(|a| a.contains("Poly Haven")));
        // Malformed digest, duplicate path, traversal paths.
        let mut bad_digest = entry("a.glb", PackLicense::Cc0, "kenney", None);
        bad_digest.digest = "XYZ".to_string();
        let e = validate_pack("pack", &[bad_digest], &policy).unwrap_err();
        assert_eq!(e.code, GLB_PACK_INVALID);
        let dup = entry("a.glb", PackLicense::Cc0, "kenney", None);
        let e = validate_pack("pack", &[dup.clone(), dup], &policy).unwrap_err();
        assert_eq!(e.code, GLB_PACK_INVALID);
        for path in [
            "../a.glb",
            "/abs/a.glb",
            "https://x.test/a.glb",
            "a\\b.glb",
            "./a.glb",
        ] {
            let e = validate_pack(
                "pack",
                &[entry(path, PackLicense::Cc0, "kenney", None)],
                &policy,
            )
            .unwrap_err();
            assert_eq!(e.code, GLB_TRAVERSAL, "{path}: {e}");
        }
        // Digest verification against caller-supplied bytes.
        let bytes = two_boxes_glb();
        let pinned = PackEntry {
            path: "a.glb".to_string(),
            digest: content_hash(&bytes),
            license: PackLicense::Cc0,
            source: "kenney".to_string(),
            attribution: None,
        };
        verify_pack_bytes(
            "pack",
            std::slice::from_ref(&pinned),
            &[("a.glb".to_string(), bytes.clone())],
            &policy,
        )
        .unwrap();
        let e = verify_pack_bytes(
            "pack",
            &[pinned],
            &[("a.glb".to_string(), b"other".to_vec())],
            &policy,
        )
        .unwrap_err();
        assert_eq!(e.code, GLB_PACK_INVALID);
        assert!(e.message.contains("mismatch"), "{e}");
    }

    #[cfg(feature = "glb-interop")]
    #[test]
    fn load_under_base_traversal_battery() {
        let root = std::env::temp_dir().join(format!("sai081-it-{}", std::process::id()));
        let base = root.join("pack");
        std::fs::create_dir_all(&base).unwrap();
        let bytes = two_boxes_glb();
        std::fs::write(root.join("outside.glb"), &bytes).unwrap();
        std::fs::write(base.join("inside.glb"), &bytes).unwrap();
        let budget = GlbBudget::default();
        // Inside the base: admitted.
        let g = load_glb_under("s", &base, "inside.glb", &budget).unwrap();
        assert_eq!(g.vertices, 16);
        let imported = import_canonical_under(
            "s",
            &base,
            "inside.glb",
            &budget,
            &CanonicalImportOptions::default(),
        )
        .unwrap();
        assert_eq!(imported.parts.len(), 2);
        // Lexical escapes and absolute paths: refused before reading.
        for rel in ["../outside.glb", "sub/../../outside.glb", "/etc/passwd.glb"] {
            let e = load_glb_under("s", &base, rel, &budget).unwrap_err();
            assert_eq!(e.code, GLB_TRAVERSAL, "{rel}: {e}");
        }
        // Symlink escape: canonical resolution leaves the base.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("outside.glb"), base.join("link.glb")).unwrap();
            let e = load_glb_under("s", &base, "link.glb", &budget).unwrap_err();
            assert_eq!(e.code, GLB_TRAVERSAL, "{e}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
