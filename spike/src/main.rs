//! SAI-025 spike: per-actor occlusion on GPU without a window, extending the
//! SAI-024 headless Bevy probe (same SubApps pumping, same camera poses).
//!
//! Condition (1) of the SAI-024 expansion decision is implemented here: an
//! integer-ID mask instead of 8-bit colour.
//!
//! Format (declared, exact-equality decoded):
//! - ID mask: `Rgba8Unorm` (linear) target. Each pixel's RGB bytes are the
//!   little-endian 24 bits of the front actor's integer ID:
//!   `id = R | G<<8 | B<<16`. ID 0 is the background (clear colour) and never
//!   collides with an actor because actor IDs start at 1 and are capped at
//!   2^24-1 (`MAX_ACTOR_ID`). Alpha is written as 255 and not decoded.
//! - Depth mask: same encoding of the linear Euclidean distance from the
//!   camera to the fragment, in millimetres (u24le). Reported in cm
//!   (`mm / 10`), comparable to the CPU occlusion depth in `planner.rs`
//!   (nearest blocked ray `t`, in cm).
//!
//! Both masks come from one custom material (`ProbeMaterial`): `kind=0`
//! writes the actor ID, `kind=1` writes the depth of the same fragment.
//! Because IDs travel in integer material data and are written as exact
//! byte fractions, decoding is equality-based: any pixel whose decoded ID
//! is not an assigned actor/background is counted as `unknown` (must be 0).
//!
//! Tessellation budget (condition (2) of SAI-024): every asset's triangle
//! count is measured at startup and asserted against
//! `MAX_TRIS_PER_ASSET`. The sphere uses the SAI-024 UV tessellation
//! (160x120); cuboids are 12 triangles.
//!
//! Pose math mirrors `src/scene.rs` View::build / Layout::puerto of the
//! saiakera crate (copied values; the product crate is not modified):
//! W=576 H=324, vertical half-FOV 19 deg, smoothstep dolly, drone bob
//! 0.12*sin(seconds*2.7) with seconds = frame/24.
//!
//! SAI-186 adds the `toon` mode: the typed cartoon-ink
//! look (`saiakera::toon`) on the device — neutral RGB with
//! ink disabled (no hull entities or ink handles exist),
//! then scaled back-face ink hulls, then ID invariance.
//! Band quantization stays with the portable consumer and
//! is reported unsupported here; no user shader text.
//!
//! Usage: sai025-bevy-spike [sequential|reordered|sweep12|two-obstacles|limitations|procedural|capabilities|look|toon|focus|resolved|resolved-cpu|encode|profile [cpu|bevy|both]]
//! Output: one JSON object per line (startup row, then per-mode rows).
//!
//! SAI-072 adds two modes beside the Puerto probes: `procedural`
//! renders the generic contract scene (SAI-069 descriptors +
//! SAI-070 resolved affines; RGB lit/shadow pass, integer ID and
//! linear depth passes, CPU-oracle parity row), and
//! `capabilities` prints the declared capability matrix without
//! creating a GPU device. Puerto modes now also carry live CPU
//! oracle columns computed through the `saiakera` core.
//! SAI-078 adds the `look` mode: the same generic scene under
//! the `neutral` and `industrial-night` cinematic catalog
//! profiles (`standard/materials`, `standard/lighting`) at one
//! declared `(seed, time_s)`, reporting the RGB A/B difference
//! plus geometry/CPU/ID invariance evidence. Appearance never
//! enters measurement: see `src/look.rs`.
//! SAI-091 adds the `resolved` modes: both renderers consume
//! identical resolved transforms (SAI-085 FK worlds, SAI-089
//! track replay frames, SAI-070 resolved instances) as data —
//! the backend steps nothing — with rigid attachments first,
//! gate-checked Bevy skinning for compatible GLB-style skins,
//! per-actor mask aggregation and CPU-vs-GPU agreement metrics
//! reported separately: see `src/resolved.rs`.

use std::panic::AssertUnwindSafe;
use std::sync::OnceLock;
use std::time::Instant;

use bevy::app::{AppLabel, SubApps};
use bevy::asset::Asset;
use bevy::camera::{ImageRenderTarget, Projection, PerspectiveProjection, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::mesh::{Indices, MeshBuilder, SphereKind, SphereMeshBuilder};
use bevy::pbr::{Material, MaterialPlugin};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    AsBindGroup, BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode, PollType,
    TexelCopyBufferInfo, TexelCopyBufferLayout, TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice, RenderQueue};
use bevy::render::texture::GpuImage;
use bevy::render::{RenderApp, RenderPlugin};
use bevy::shader::{Shader, ShaderRef};
use bevy::window::ExitCondition;

// SAI-072: the promoted generic adapter (contract + procedural
// renderer) lives beside the proven Puerto probe below; both
// share ProbeMaterial, the u24 decode and the readback sizing.
mod contract;
mod encode;
mod focus;
mod look;
mod procedural;
mod toon;
mod profile;
mod resolved;

pub(crate) const W: u32 = 576;
pub(crate) const H: u32 = 324;
const FRAMES: f32 = 120.0;
const FPS: f32 = 24.0;
const RADIUS: f32 = 1.21;
const PIER_LO: Vec3 = Vec3::new(-0.99, -0.1, 2.50);
const PIER_HI: Vec3 = Vec3::new(0.99, 6.4, 3.35);
const DRONE_REST: Vec3 = Vec3::new(0.0, 2.34, -2.0);
const TARGET: Vec3 = Vec3::new(0.0, 2.32, -2.0);

/// Integer actor IDs. 0 is reserved for the background and is never assigned
/// to an actor, so it cannot collide with any actor ID.
const BACKGROUND_ID: u32 = 0;
const SUBJECT_ID: u32 = 1;
const PIER_ID: u32 = 2;
const PIER2_ID: u32 = 3;
const MAX_ACTOR_ID: u32 = (1 << 24) - 1;

/// Tessellation in force (SAI-024 values) and the per-asset triangle budget
/// declared for condition (2): no asset in this probe may exceed it.
const SPHERE_SECTORS: u32 = 160;
const SPHERE_STACKS: u32 = 120;
const MAX_TRIS_PER_ASSET: u32 = 50_000;

/// Puerto rule values, mirrored from `examples/puerto.json` (the spike does
/// not read product files; the evaluator below copies `failure_at`).
const TOTAL_FRAMES: u32 = 120;
const KEEP_HIDDEN_UNTIL: u32 = 24;
const MAX_VISIBLE_BEFORE_PCT: u32 = 5;
const SHOW_FROM: u32 = 72;
const MIN_VISIBLE_PCT: u32 = 90;
const MIN_SCREEN_PCT: u32 = 3;
const BASE_END_CM: u16 = 200;
/// The twelve Puerto variants: base 200 plus the eleven candidates.
const SWEEP_ENDS_CM: [u16; 12] = [200, 250, 300, 350, 400, 450, 500, 550, 600, 650, 700, 800];

pub(crate) const PROBE_WGSL: &str = r#"
#import bevy_pbr::forward_io::{VertexOutput, FragmentOutput};
#import bevy_pbr::mesh_view_bindings::view;

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> probe_id: u32;
@group(#{MATERIAL_BIND_GROUP}) @binding(1) var<uniform> probe_kind: u32;

fn encode24(v: u32) -> vec3<f32> {
    return vec3<f32>(
        f32(v & 255u) / 255.0,
        f32((v >> 8u) & 255u) / 255.0,
        f32((v >> 16u) & 255u) / 255.0,
    );
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) _front: bool) -> FragmentOutput {
    var value = probe_id;
    if (probe_kind == 1u) {
        // Linear depth: Euclidean distance camera -> fragment, in metres,
        // stored as millimetres in the same u24le byte encoding.
        let d_m = length(in.world_position.xyz - view.world_position);
        value = u32(clamp(d_m * 1000.0 + 0.5, 0.0, 16777215.0));
    }
    var out: FragmentOutput;
    let c = encode24(value);
    out.color = vec4<f32>(c, 1.0);
    return out;
}
"#;

pub(crate) static PROBE_SHADER: OnceLock<Handle<Shader>> = OnceLock::new();

/// One material type for both passes: `kind=0` writes the actor ID,
/// `kind=1` writes the linear depth in millimetres.
#[derive(AsBindGroup, Debug, Clone, Asset, TypePath)]
pub(crate) struct ProbeMaterial {
    #[uniform(0)]
    pub(crate) id: u32,
    #[uniform(1)]
    pub(crate) kind: u32,
}

impl Material for ProbeMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Handle(
            PROBE_SHADER
                .get()
                .expect("probe shader registered in Spike::new")
                .clone(),
        )
    }
}

/// CPU pose for (frame, end_cm), mirror of View::build in scene.rs.
fn pose(frame: u16, end_cm: u16) -> (Vec3, Vec3) {
    let u = frame as f32 / (FRAMES - 1.0);
    let x = end_cm as f32 * 0.01 * u * u * (3.0 - 2.0 * u);
    let eye = Vec3::new(x, 2.0 + 0.55 * u, 8.0);
    let seconds = frame as f32 / FPS;
    let drone = DRONE_REST + Vec3::new(0.0, 0.12 * (seconds * 2.7).sin(), 0.0);
    (eye, drone)
}

/// Decodes one pixel's RGB bytes as the u24le integer (actor ID or mm depth).
pub(crate) fn decode24(px: &[u8]) -> u32 {
    u32::from(px[0]) | (u32::from(px[1]) << 8) | (u32::from(px[2]) << 16)
}

fn tri_count(mesh: &Mesh) -> u32 {
    match mesh.indices() {
        Some(Indices::U16(v)) => (v.len() / 3) as u32,
        Some(Indices::U32(v)) => (v.len() / 3) as u32,
        None => 0,
    }
}

/// Actor declaration for the transparency guard (AC3): the ID pass only
/// supports opaque actors; a transparent actor is an explicit limitation,
/// never a verdict.
#[derive(Clone, Copy)]
struct ActorSpec {
    id: u32,
    name: &'static str,
    transparent: bool,
}

#[derive(Debug)]
enum Limitation {
    TransparentActor { name: &'static str, id: u32 },
    DeviceAbsentSimulated,
    DeviceAbsentReal(String),
}

fn limitation_json(l: &Limitation) -> String {
    match l {
        Limitation::TransparentActor { name, id } => format!(
            "{{\"row\":\"limitation\",\"kind\":\"transparent_actor\",\"status\":\"unsupported\",\"actor\":\"{}\",\"actor_id\":{},\"detail\":\"integer ID mask requires opaque actors; no verdict issued\"}}",
            name, id
        ),
        Limitation::DeviceAbsentSimulated => {
            "{\"row\":\"limitation\",\"kind\":\"device_absent\",\"status\":\"simulated_absent\",\"detail\":\"no rendering device (simulated probe); no verdict issued\"}".to_string()
        }
        Limitation::DeviceAbsentReal(msg) => format!(
            "{{\"row\":\"limitation\",\"kind\":\"device_absent\",\"status\":\"device_unavailable\",\"detail\":\"{}\"}}",
            msg.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " ")
        ),
    }
}

fn ensure_opaque(specs: &[ActorSpec]) -> Result<(), Limitation> {
    for s in specs {
        assert!(
            s.id >= 1 && s.id <= MAX_ACTOR_ID,
            "actor id {} outside 1..={MAX_ACTOR_ID}",
            s.id
        );
        if s.transparent {
            return Err(Limitation::TransparentActor {
                name: s.name,
                id: s.id,
            });
        }
    }
    Ok(())
}

fn ensure_device(force_absent: bool) -> Result<(), Limitation> {
    if force_absent {
        Err(Limitation::DeviceAbsentSimulated)
    } else {
        Ok(())
    }
}

fn default_specs() -> [ActorSpec; 3] {
    [
        ActorSpec { id: SUBJECT_ID, name: "subject", transparent: false },
        ActorSpec { id: PIER_ID, name: "pier", transparent: false },
        ActorSpec { id: PIER2_ID, name: "pier2", transparent: false },
    ]
}

/// Partition of the isolated subject silhouette by front ID in the full
/// render. `vis + occ_by[each occluder] == iso` by construction (AC4).
#[derive(Default, Clone, Copy)]
struct PairMeasure {
    iso_px: u32,
    vis_px: u32,
    occ_by_pier: u32,
    occ_by_pier2: u32,
    unknown_iso: u32,
    unknown_vis: u32,
    clipped: bool,
}

fn partition(iso: &[u8], full: &[u8]) -> PairMeasure {
    let mut m = PairMeasure::default();
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            let iso_id = decode24(&iso[i..i + 4]);
            let full_id = decode24(&full[i..i + 4]);
            if iso_id != BACKGROUND_ID && iso_id != SUBJECT_ID {
                m.unknown_iso += 1;
            }
            if !matches!(full_id, BACKGROUND_ID | SUBJECT_ID | PIER_ID | PIER2_ID) {
                m.unknown_vis += 1;
            }
            if iso_id == SUBJECT_ID {
                m.iso_px += 1;
                if x == 0 || y == 0 || x == W - 1 || y == H - 1 {
                    m.clipped = true;
                }
                match full_id {
                    SUBJECT_ID => m.vis_px += 1,
                    PIER_ID => m.occ_by_pier += 1,
                    PIER2_ID => m.occ_by_pier2 += 1,
                    _ => {}
                }
            }
        }
    }
    m
}

/// Minimum linear depth (cm) over pixels where the isolated silhouette is
/// the subject and the front ID is `occ_id`. Depth pixels store mm (u24le).
fn depth_min_cm(iso: &[u8], full: &[u8], depth: &[u8], occ_id: u32) -> Option<f64> {
    let mut best_mm: Option<u32> = None;
    for i in (0..W * H).map(|p| (p * 4) as usize) {
        if decode24(&iso[i..i + 4]) == SUBJECT_ID && decode24(&full[i..i + 4]) == occ_id {
            let mm = decode24(&depth[i..i + 4]);
            best_mm = Some(best_mm.map_or(mm, |b| b.min(mm)));
        }
    }
    best_mm.map(|mm| f64::from(mm) / 10.0)
}

#[derive(Clone, Copy)]
pub(crate) struct Times {
    pub(crate) submit_ms: f64,
    pub(crate) gpu_wait_ms: f64,
    pub(crate) read_ms: f64,
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

struct Spike {
    apps: SubApps,
    target: Handle<Image>,
    camera: Entity,
    drone: Entity,
    pier: Entity,
    pier2: Entity,
    id_subject: Handle<ProbeMaterial>,
    id_pier: Handle<ProbeMaterial>,
    id_pier2: Handle<ProbeMaterial>,
    depth_mat: Handle<ProbeMaterial>,
    sphere_tris: u32,
    cuboid_tris: u32,
    buffer: Option<bevy::render::render_resource::Buffer>,
    padded_row: usize,
}

impl Spike {
    fn new() -> (Self, f64) {
        let t0 = Instant::now();
        let render_plugin = RenderPlugin {
            synchronous_pipeline_compilation: true,
            ..default()
        };
        let window_plugin = WindowPlugin {
            primary_window: None,
            exit_condition: ExitCondition::DontExit,
            ..default()
        };
        let mut app = App::new();
        app.insert_resource(ClearColor(Color::BLACK))
            .add_plugins(
                // No bevy_winit feature: WinitPlugin is not in DefaultPlugins,
                // there is no event loop and no window is ever created.
                DefaultPlugins
                    .set(ImagePlugin::default_nearest())
                    .set(window_plugin)
                    .set(render_plugin),
            )
            .add_plugins(MaterialPlugin::<ProbeMaterial>::default());
        app.finish();
        app.cleanup();
        let mut apps = std::mem::take(app.sub_apps_mut());
        let construct_ms = ms(t0.elapsed());

        // Embed the probe shader and publish its handle for the static
        // Material::fragment_shader() hook.
        let shader_handle = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Shader>>()
                .add(Shader::from_wgsl(PROBE_WGSL, "sai025_probe.wgsl"))
        };
        let _ = PROBE_SHADER.set(shader_handle);

        // Render target image 576x324, copyable back to CPU. Linear format:
        // the ID/depth bytes must round-trip exactly (no sRGB conversion).
        let mut target_image = Image::new_target_texture(W, H, TextureFormat::Rgba8Unorm, None);
        target_image.texture_descriptor.usage |=
            TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
        let target = apps
            .main
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(target_image);

        let sphere_mesh = SphereMeshBuilder::new(
            RADIUS,
            SphereKind::Uv {
                sectors: SPHERE_SECTORS,
                stacks: SPHERE_STACKS,
            },
        )
        .build();
        let sphere_tris = tri_count(&sphere_mesh);
        assert!(
            sphere_tris <= MAX_TRIS_PER_ASSET,
            "sphere {sphere_tris} tris exceeds budget {MAX_TRIS_PER_ASSET}"
        );
        let pier_size = PIER_HI - PIER_LO;
        let pier_center = (PIER_HI + PIER_LO) * 0.5;
        let pier_mesh: Mesh = Cuboid::new(pier_size.x, pier_size.y, pier_size.z).into();
        let cuboid_tris = tri_count(&pier_mesh);
        assert!(
            cuboid_tris <= MAX_TRIS_PER_ASSET,
            "cuboid {cuboid_tris} tris exceeds budget {MAX_TRIS_PER_ASSET}"
        );
        let sphere_handle = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(sphere_mesh)
        };
        let pier_handle = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(pier_mesh)
        };
        let pier2_handle = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(Cuboid::new(1.7, 3.2, 0.5))
        };
        let mut add_mat = |id: u32, kind: u32| {
            apps.main
                .world_mut()
                .resource_mut::<Assets<ProbeMaterial>>()
                .add(ProbeMaterial { id, kind })
        };
        let id_subject = add_mat(SUBJECT_ID, 0);
        let id_pier = add_mat(PIER_ID, 0);
        let id_pier2 = add_mat(PIER2_ID, 0);
        let depth_mat = add_mat(0, 1);

        let world = apps.main.world_mut();
        let drone = world
            .spawn((
                Mesh3d(sphere_handle),
                MeshMaterial3d::<ProbeMaterial>(id_subject.clone()),
                Transform::from_translation(DRONE_REST),
                Visibility::Visible,
            ))
            .id();
        let pier = world
            .spawn((
                Mesh3d(pier_handle),
                MeshMaterial3d::<ProbeMaterial>(id_pier.clone()),
                Transform::from_translation(pier_center),
                Visibility::Visible,
            ))
            .id();
        let pier2 = world
            .spawn((
                Mesh3d(pier2_handle),
                MeshMaterial3d::<ProbeMaterial>(id_pier2.clone()),
                Transform::from_translation(Vec3::new(0.55, 2.4, 1.4)),
                Visibility::Hidden,
            ))
            .id();
        let camera = world
            .spawn((
                Camera3d::default(),
                Camera {
                    clear_color: Color::BLACK.into(),
                    ..default()
                },
                RenderTarget::Image(ImageRenderTarget {
                    handle: target.clone(),
                    scale_factor: 1.0,
                }),
                Projection::Perspective(PerspectiveProjection {
                    fov: 38.0f32.to_radians(),
                    aspect_ratio: W as f32 / H as f32,
                    near: 0.1,
                    far: 100.0,
                    ..default()
                }),
                Transform::IDENTITY,
                Tonemapping::None,
                Msaa::Off,
            ))
            .id();
        (
            Spike {
                apps,
                target,
                camera,
                drone,
                pier,
                pier2,
                id_subject,
                id_pier,
                id_pier2,
                depth_mat,
                sphere_tris,
                cuboid_tris,
                buffer: None,
                padded_row: 0,
            },
            construct_ms,
        )
    }

    /// One bare update so the render device exists, then create the readback
    /// buffer. Returns the first-update duration in ms.
    fn init_device(&mut self) -> f64 {
        let t0 = Instant::now();
        self.apps.update();
        let first_ms = ms(t0.elapsed());
        let padded_row = RenderDevice::align_copy_bytes_per_row(W as usize * 4);
        let buffer = {
            let device = self.apps.main.world().resource::<RenderDevice>();
            device.create_buffer(&bevy::render::render_resource::BufferDescriptor {
                label: Some("sai025-readback"),
                size: (padded_row * H as usize) as u64,
                usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        self.buffer = Some(buffer);
        self.padded_row = padded_row;
        {
            let device = self.apps.main.world().resource::<RenderDevice>();
            device
                .wgpu_device()
                .poll(PollType::Wait {
                    submission_index: None,
                    timeout: None,
                })
                .expect("poll after first update");
        }
        first_ms
    }

    fn adapter_json(&self) -> String {
        let info = self.apps.main.world().resource::<RenderAdapterInfo>();
        let info = &info.0;
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        format!(
            "{{\"name\":\"{}\",\"driver\":\"{}\",\"driver_info\":\"{}\",\"backend\":\"{:?}\",\"device_type\":\"{:?}\",\"vendor\":{},\"device\":{}}}",
            esc(&info.name),
            esc(&info.driver),
            esc(&info.driver_info),
            info.backend,
            info.device_type,
            info.vendor,
            info.device
        )
    }

    fn set_pose(&mut self, frame: u16, end_cm: u16, pier_visible: bool, pier2_visible: bool) {
        let (eye, drone_pos) = pose(frame, end_cm);
        let cam_t = Transform::from_translation(eye).looking_at(TARGET, Vec3::Y);
        let world = self.apps.main.world_mut();
        *world.get_mut::<Transform>(self.camera).expect("camera") = cam_t;
        *world.get_mut::<Transform>(self.drone).expect("drone") =
            Transform::from_translation(drone_pos);
        *world.get_mut::<Visibility>(self.pier).expect("pier") = if pier_visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        *world.get_mut::<Visibility>(self.pier2).expect("pier2") = if pier2_visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }

    /// Swaps every actor's material between the ID pass (kind=0) and the
    /// depth pass (kind=1) of the same ProbeMaterial type.
    fn set_pass(&mut self, depth_pass: bool) {
        let (d, p, p2) = if depth_pass {
            (
                self.depth_mat.clone(),
                self.depth_mat.clone(),
                self.depth_mat.clone(),
            )
        } else {
            (
                self.id_subject.clone(),
                self.id_pier.clone(),
                self.id_pier2.clone(),
            )
        };
        let world = self.apps.main.world_mut();
        *world
            .get_mut::<MeshMaterial3d<ProbeMaterial>>(self.drone)
            .expect("drone material") = MeshMaterial3d(d);
        *world
            .get_mut::<MeshMaterial3d<ProbeMaterial>>(self.pier)
            .expect("pier material") = MeshMaterial3d(p);
        *world
            .get_mut::<MeshMaterial3d<ProbeMaterial>>(self.pier2)
            .expect("pier2 material") = MeshMaterial3d(p2);
    }

    fn poll_wait(&self) {
        let device = self.apps.main.world().resource::<RenderDevice>();
        device
            .wgpu_device()
            .poll(PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .expect("device poll");
    }

    /// Copies the current render target into a freshly mapped CPU buffer and
    /// returns the unpadded RGBA bytes (W*H*4). Same readback as SAI-024.
    fn readback(&mut self) -> Vec<u8> {
        let padded_row = self.padded_row;
        {
            let render_world = self
                .apps
                .sub_apps
                .get(&RenderApp.intern())
                .expect("render sub-app")
                .world();
            let gpu_images = render_world.resource::<RenderAssets<GpuImage>>();
            let gpu = gpu_images.get(&self.target).expect("gpu target image");
            let device = self.apps.main.world().resource::<RenderDevice>();
            let buffer = self.buffer.as_ref().expect("readback buffer");
            let mut encoder =
                device.create_command_encoder(&CommandEncoderDescriptor::default());
            encoder.copy_texture_to_buffer(
                gpu.texture.as_image_copy(),
                TexelCopyBufferInfo {
                    buffer,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded_row as u32),
                        rows_per_image: None,
                    },
                },
                Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
            );
            let queue = render_world.resource::<RenderQueue>();
            queue.submit(std::iter::once(encoder.finish()));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.buffer
            .as_ref()
            .expect("readback buffer")
            .slice(..)
            .map_async(MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        self.poll_wait();
        rx.recv().expect("map_async callback").expect("buffer map");
        let row_bytes = W as usize * 4;
        let mut out = Vec::with_capacity(row_bytes * H as usize);
        {
            let mapped = self
                .buffer
                .as_ref()
                .expect("readback buffer")
                .slice(..)
                .get_mapped_range();
            for row in mapped.chunks(padded_row).take(H as usize) {
                out.extend_from_slice(&row[..row_bytes]);
            }
        }
        self.buffer.as_ref().expect("readback buffer").unmap();
        out
    }

    /// One rendered pass (ID or depth) with times kept separate.
    fn render_raw(
        &mut self,
        frame: u16,
        end_cm: u16,
        pier_visible: bool,
        pier2_visible: bool,
        depth_pass: bool,
    ) -> (Vec<u8>, Times) {
        self.set_pose(frame, end_cm, pier_visible, pier2_visible);
        self.set_pass(depth_pass);
        let t0 = Instant::now();
        self.apps.update();
        let submit_ms = ms(t0.elapsed());
        let t1 = Instant::now();
        self.poll_wait();
        let gpu_wait_ms = ms(t1.elapsed());
        let t2 = Instant::now();
        let data = self.readback();
        let read_ms = ms(t2.elapsed());
        (data, Times {
            submit_ms,
            gpu_wait_ms,
            read_ms,
        })
    }

    /// Isolated (subject only) + full renders and their partition.
    fn measure_pair(
        &mut self,
        frame: u16,
        end_cm: u16,
        pier_visible: bool,
        pier2_visible: bool,
    ) -> (PairMeasure, Vec<u8>, Vec<u8>, Times, Times) {
        let (iso, t_iso) = self.render_raw(frame, end_cm, false, false, false);
        let (full, t_vis) = self.render_raw(frame, end_cm, pier_visible, pier2_visible, false);
        let m = partition(&iso, &full);
        (m, iso, full, t_iso, t_vis)
    }

    /// AC4 fixture: two overlapping opaque cuboids in front of the subject.
    /// occ A (pier entity, ID 2) is farther; occ B (pier2 entity, ID 3) is
    /// nearer the camera, so B is the front ID in their overlap. Both cover
    /// the subject silhouette interior (no grazing of its border).
    fn setup_two_obstacles(&mut self) {
        let occ_a = self
            .apps
            .main
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(1.6, 3.2, 0.5));
        let occ_b = self
            .apps
            .main
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(1.6, 3.2, 0.5));
        let world = self.apps.main.world_mut();
        *world.get_mut::<Mesh3d>(self.pier).expect("pier mesh") = Mesh3d(occ_a);
        *world.get_mut::<Transform>(self.pier).expect("pier transform") =
            Transform::from_translation(Vec3::new(0.90, 2.4, 0.9));
        *world.get_mut::<Mesh3d>(self.pier2).expect("pier2 mesh") = Mesh3d(occ_b);
        *world.get_mut::<Transform>(self.pier2).expect("pier2 transform") =
            Transform::from_translation(Vec3::new(0.45, 2.4, 1.6));
    }
}

/// Mirror of `planner::failure_at` (integer rule, same check order).
fn failure_at_gpu(frame: u32, m: &PairMeasure) -> Option<&'static str> {
    let v = 100 * m.vis_px;
    let area = m.iso_px;
    if area == 0 {
        Some("out_of_view")
    } else if m.clipped {
        Some("clipped")
    } else if frame < KEEP_HIDDEN_UNTIL && v > MAX_VISIBLE_BEFORE_PCT * area {
        Some("early_reveal")
    } else if frame >= SHOW_FROM && v < MIN_VISIBLE_PCT * area {
        Some("occluded")
    } else if frame >= SHOW_FROM && v < MIN_SCREEN_PCT * (W * H) {
        Some("too_small")
    } else {
        None
    }
}

struct EndEval {
    end_cm: u16,
    passed: bool,
    failed_frames: u32,
    first_failure: Option<(u32, &'static str)>,
    reveal_min_pct: f64,
    reveal_min_frame: u32,
    f72_iso: u32,
    f72_vis: u32,
    f72_occ_pier: u32,
    unknown_total: u32,
}

/// Full-trajectory GPU evaluation of one candidate end (120 frames,
/// isolated + full ID renders per frame), mirroring the CPU evaluator.
fn evaluate_end(spike: &mut Spike, end_cm: u16) -> EndEval {
    let mut passed = true;
    let mut failed_frames = 0u32;
    let mut first_failure = None;
    let mut reveal_min_pct = 100.0f64;
    let mut reveal_min_frame = SHOW_FROM;
    let (mut f72_iso, mut f72_vis, mut f72_occ_pier) = (0u32, 0u32, 0u32);
    let mut unknown_total = 0u32;
    for frame in 0..TOTAL_FRAMES {
        let (m, _, _, _, _) = spike.measure_pair(frame as u16, end_cm, true, false);
        unknown_total += m.unknown_iso + m.unknown_vis;
        if frame == SHOW_FROM {
            f72_iso = m.iso_px;
            f72_vis = m.vis_px;
            f72_occ_pier = m.occ_by_pier;
        }
        if frame >= SHOW_FROM && m.iso_px > 0 {
            let pct = 100.0 * f64::from(m.vis_px) / f64::from(m.iso_px);
            if pct < reveal_min_pct {
                reveal_min_pct = pct;
                reveal_min_frame = frame;
            }
        }
        if let Some(reason) = failure_at_gpu(frame, &m) {
            passed = false;
            failed_frames += 1;
            if first_failure.is_none() {
                first_failure = Some((frame, reason));
            }
        }
    }
    EndEval {
        end_cm,
        passed,
        failed_frames,
        first_failure,
        reveal_min_pct,
        reveal_min_frame,
        f72_iso,
        f72_vis,
        f72_occ_pier,
        unknown_total,
    }
}

/// Pixels of the isolated subject silhouette whose front ID in `mask` is `id`.
fn count_on_subject(iso: &[u8], mask: &[u8], id: u32) -> u32 {
    let mut n = 0u32;
    for i in (0..W * H).map(|p| (p * 4) as usize) {
        if decode24(&iso[i..i + 4]) == SUBJECT_ID && decode24(&mask[i..i + 4]) == id {
            n += 1;
        }
    }
    n
}

/// Pixels of the isolated subject silhouette covered by A in `mask_a` and
/// by B in `mask_b` at once (the would-be double-counted overlap).
fn count_both_cover(iso: &[u8], mask_a: &[u8], mask_b: &[u8], id_a: u32, id_b: u32) -> u32 {
    let mut n = 0u32;
    for i in (0..W * H).map(|p| (p * 4) as usize) {
        if decode24(&iso[i..i + 4]) == SUBJECT_ID
            && decode24(&mask_a[i..i + 4]) == id_a
            && decode24(&mask_b[i..i + 4]) == id_b
        {
            n += 1;
        }
    }
    n
}

fn fmt_opt_cm(v: Option<f64>) -> String {
    match v {
        Some(x) => format!("{x:.1}"),
        None => "null".to_string(),
    }
}

fn run_gpu_mode(mode: &str) -> i32 {
    let (mut spike, construct_ms) = Spike::new();
    let first_ms = spike.init_device();
    let t_pre = Instant::now();
    for _ in 0..3 {
        let _ = spike.render_raw(72, 500, true, false, false);
    }
    let preroll_ms = ms(t_pre.elapsed());
    println!(
        "{{\"row\":\"startup\",\"mode\":\"{}\",\"construct_ms\":{:.3},\"first_update_ms\":{:.3},\"preroll3_ms\":{:.3},\"arranque_ms\":{:.3},\"sphere_tris\":{},\"cuboid_tris\":{},\"tri_budget_per_asset\":{},\"id_encoding\":\"u24le_rgb\",\"depth_encoding\":\"u24le_millimetres_euclidean_from_camera\",\"ids\":{{\"background\":0,\"subject\":1,\"pier\":2,\"pier2\":3}},\"adapter\":{}}}",
        mode,
        construct_ms,
        first_ms,
        preroll_ms,
        construct_ms + first_ms + preroll_ms,
        spike.sphere_tris,
        spike.cuboid_tris,
        MAX_TRIS_PER_ASSET,
        spike.adapter_json()
    );

    match mode {
        "sweep12" => {
            let mut valid: Vec<u16> = Vec::new();
            for end in SWEEP_ENDS_CM {
                let ev = evaluate_end(&mut spike, end);
                let (_, iso72, full72, _, _) = spike.measure_pair(72, end, true, false);
                let (depth72, _) = spike.render_raw(72, end, true, false, true);
                let dcm = depth_min_cm(&iso72, &full72, &depth72, PIER_ID);
                if ev.passed {
                    valid.push(end);
                }
                let ff = match ev.first_failure {
                    Some((f, r)) => format!("[{f},\"{r}\"]"),
                    None => "null".to_string(),
                };
                println!(
                    "{{\"row\":\"sweep_end\",\"mode\":\"sweep12\",\"end_cm\":{},\"passed\":{},\"failed_frames\":{},\"first_failure\":{},\"reveal_min_pct\":{:.4},\"reveal_min_frame\":{},\"f72_iso\":{},\"f72_vis\":{},\"f72_occ_pier\":{},\"f72_occ_depth_cm\":{},\"unknown_total\":{}}}",
                    ev.end_cm,
                    ev.passed,
                    ev.failed_frames,
                    ff,
                    ev.reveal_min_pct,
                    ev.reveal_min_frame,
                    ev.f72_iso,
                    ev.f72_vis,
                    ev.f72_occ_pier,
                    fmt_opt_cm(dcm),
                    ev.unknown_total
                );
            }
            let choice = valid
                .iter()
                .min_by_key(|e| ((*e).abs_diff(BASE_END_CM), **e))
                .copied();
            let valid_json = valid
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let choice_json = choice.map_or_else(|| "null".to_string(), |c| c.to_string());
            println!(
                "{{\"row\":\"sweep_summary\",\"mode\":\"sweep12\",\"valid\":[{}],\"choice_cm\":{},\"base_cm\":{}}}",
                valid_json, choice_json, BASE_END_CM
            );
            0
        }
        "two-obstacles" => {
            spike.setup_two_obstacles();
            let (frame, end) = (72u16, 500u16);
            let (iso, _) = spike.render_raw(frame, end, false, false, false);
            let (only_a, _) = spike.render_raw(frame, end, true, false, false);
            let (only_b, _) = spike.render_raw(frame, end, false, true, false);
            let (full, _) = spike.render_raw(frame, end, true, true, false);
            let (depth, _) = spike.render_raw(frame, end, true, true, true);
            let pm = partition(&iso, &full);
            let occ_a_alone = count_on_subject(&iso, &only_a, PIER_ID);
            let occ_b_alone = count_on_subject(&iso, &only_b, PIER2_ID);
            let overlap = count_both_cover(&iso, &only_a, &only_b, PIER_ID, PIER2_ID);
            let da = depth_min_cm(&iso, &full, &depth, PIER_ID);
            let db = depth_min_cm(&iso, &full, &depth, PIER2_ID);
            let sum_ok = pm.iso_px == pm.vis_px + pm.occ_by_pier + pm.occ_by_pier2;
            let alone_ok = occ_a_alone + occ_b_alone
                == pm.occ_by_pier + pm.occ_by_pier2 + overlap;
            println!(
                "{{\"row\":\"two_obstacles\",\"mode\":\"two-obstacles\",\"frame\":{},\"end_cm\":{},\"iso_px\":{},\"vis_px\":{},\"occ_a_front_px\":{},\"occ_b_front_px\":{},\"occ_a_alone_px\":{},\"occ_b_alone_px\":{},\"overlap_both_cover_px\":{},\"sum_ok\":{},\"alone_minus_overlap_ok\":{},\"depth_a_cm\":{},\"depth_b_cm\":{},\"unknown_iso\":{},\"unknown_vis\":{}}}",
                frame,
                end,
                pm.iso_px,
                pm.vis_px,
                pm.occ_by_pier,
                pm.occ_by_pier2,
                occ_a_alone,
                occ_b_alone,
                overlap,
                sum_ok,
                alone_ok,
                fmt_opt_cm(da),
                fmt_opt_cm(db),
                pm.unknown_iso,
                pm.unknown_vis
            );
            0
        }
        _ => {
            // sequential (default) and reordered share the pair measurement;
            // only the (take-end, frame) visit order differs (AC3).
            let sequence: Vec<(u16, u16)> = if mode == "reordered" {
                vec![(73, 500), (71, 500), (72, 500), (73, 550), (72, 550), (71, 550)]
            } else {
                vec![(71, 500), (72, 500), (73, 500), (71, 550), (72, 550), (73, 550)]
            };
            for (frame, end) in sequence {
                let (m, iso, full, t_iso, t_vis) =
                    spike.measure_pair(frame, end, true, false);
                let (depth, t_d) = spike.render_raw(frame, end, true, false, true);
                let dcm = depth_min_cm(&iso, &full, &depth, PIER_ID);
                let pct = if m.iso_px > 0 {
                    100.0 * f64::from(m.vis_px) / f64::from(m.iso_px)
                } else {
                    0.0
                };
                let sum_ok = m.iso_px == m.vis_px + m.occ_by_pier + m.occ_by_pier2;
                // SAI-072: live CPU oracle from the product core
                // (same frame/end), replacing the copied Puerto
                // constants as the in-process reference.
                let cpu = saiakera::planner::measure_view(
                    &saiakera::scene::View::new(frame, 120, 24, end),
                    frame,
                );
                let cpu_occ_depth = cpu
                    .occlusion
                    .map_or_else(|| "null".to_string(), |o| o.depth_cm.to_string());
                println!(
                    "{{\"row\":\"pair\",\"mode\":\"{}\",\"end_cm\":{},\"frame\":{},\"iso_px\":{},\"vis_px\":{},\"occ_pier_px\":{},\"unknown_iso\":{},\"unknown_vis\":{},\"clipped\":{},\"pct\":{:.4},\"occ_depth_cm\":{},\"sum_ok\":{},\"iso_submit_ms\":{:.3},\"iso_gpu_wait_ms\":{:.3},\"iso_read_ms\":{:.3},\"vis_submit_ms\":{:.3},\"vis_gpu_wait_ms\":{:.3},\"vis_read_ms\":{:.3},\"depth_total_ms\":{:.3},\"cpu_iso_px\":{},\"cpu_vis_px\":{},\"cpu_occ_depth_cm\":{}}}",
                    mode,
                    end,
                    frame,
                    m.iso_px,
                    m.vis_px,
                    m.occ_by_pier,
                    m.unknown_iso,
                    m.unknown_vis,
                    m.clipped,
                    pct,
                    fmt_opt_cm(dcm),
                    sum_ok,
                    t_iso.submit_ms,
                    t_iso.gpu_wait_ms,
                    t_iso.read_ms,
                    t_vis.submit_ms,
                    t_vis.gpu_wait_ms,
                    t_vis.read_ms,
                    t_d.submit_ms + t_d.gpu_wait_ms + t_d.read_ms,
                    cpu.isolated_px,
                    cpu.visible_px,
                    cpu_occ_depth
                );
            }
            0
        }
    }
}

/// AC3 probes that need no GPU: a transparent actor and a simulated absent
/// device each yield an explicit limitation row and no verdict.
fn run_limitations() -> i32 {
    let specs = [
        ActorSpec { id: SUBJECT_ID, name: "subject", transparent: false },
        ActorSpec { id: PIER_ID, name: "pier", transparent: true },
    ];
    match ensure_opaque(&specs) {
        Err(l) => println!("{}", limitation_json(&l)),
        Ok(()) => println!(
            "{{\"row\":\"limitation\",\"kind\":\"transparent_actor\",\"status\":\"unexpected_ok\"}}"
        ),
    }
    match ensure_device(true) {
        Err(l) => println!("{}", limitation_json(&l)),
        Ok(()) => println!(
            "{{\"row\":\"limitation\",\"kind\":\"device_absent\",\"status\":\"unexpected_ok\"}}"
        ),
    }
    println!("{{\"row\":\"limitations_done\",\"mode\":\"limitations\"}}");
    0
}

fn panic_message(e: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "device creation failed".to_string()
    }
}

fn main() {
    let mode = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sequential".to_string());
    if mode == "limitations" {
        std::process::exit(run_limitations());
    }
    // SAI-178 bounded headless encode: one live session
    // behind the typed local job. Same explicit-device
    // guards as `procedural`: a forced absence exits 2 with
    // a limitation row before any device is created, and a
    // device panic is a device_unavailable row, never a
    // fallback image or movie.
    // SAI-173 quality-profile measurement: `profile cpu`
    // needs no device; `bevy`/`both` take the same
    // explicit-device guards as `encode` (forced absence
    // exits 2 with a limitation row, a device panic is a
    // device_unavailable row — never a fallback verdict).
    if mode == "profile" {
        let sub = std::env::args().nth(2).unwrap_or_else(|| "both".to_string());
        if sub == "cpu" {
            std::process::exit(profile::run_profile(&sub));
        }
        let force_absent = std::env::var("SAI173_FORCE_NO_DEVICE").as_deref() == Ok("1")
            || std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(|| profile::run_profile(&sub))) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    if mode == "encode" {
        let force_absent = std::env::var("SAI178_FORCE_NO_DEVICE").as_deref() == Ok("1")
            || std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(encode::run_encode)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    // SAI-072 capability discovery needs no device: it declares
    // what the adapter does and does not support up front.
    if mode == "capabilities" {
        println!("{}", contract::capabilities_json());
        std::process::exit(0);
    }
    // SAI-091 CPU-only resolved evidence: no device is
    // created; gate, LBS and CPU-proxy rows print and the
    // exit code carries the verdict.
    if mode == "resolved-cpu" {
        std::process::exit(resolved::run_resolved_cpu());
    }
    // SAI-091 GPU resolved renderer: same explicit-device
    // guards as `procedural`. Fixture/resolution rejections
    // print their own limitation row inside run_resolved
    // before any device is created.
    if mode == "resolved" {
        let force_absent = std::env::var("SAI091_FORCE_NO_DEVICE").as_deref() == Ok("1")
            || std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(procedural::run_resolved)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    // SAI-072 generic procedural renderer. Contract rejections
    // print their own limitation row inside run_procedural;
    // a device panic lands in the same explicit
    // device_unavailable shape as the Puerto modes, never in a
    // verdict and never in a CPU fallback image.
    // SAI-078 cinematic look A/B: same guards and same
    // explicit-failure shape as `procedural`. Catalog and
    // resolution rejections print their own limitation row
    // inside run_look before any device is created.
    if mode == "look" {
        let force_absent = std::env::var("SAI078_FORCE_NO_DEVICE").as_deref() == Ok("1")
            || std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(procedural::run_look)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    // SAI-186 cartoon-ink device run: same explicit-device
    // guards as `look`; a forced absence exits 2 with a
    // limitation row before any device is created, and the
    // portable band pass is never claimed as a GPU verdict.
    if mode == "toon" {
        let force_absent = std::env::var("SAI186_FORCE_NO_DEVICE").as_deref() == Ok("1")
            || std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(procedural::run_toon)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    // SAI-187 face-focus device run: same explicit-device
    // guards as `toon`; settings/anchor/capability refusals
    // print their own limitation row inside run_focus before
    // any device is created, and no CPU optics fallback
    // exists.
    if mode == "focus" {
        let force_absent = std::env::var("SAI187_FORCE_NO_DEVICE").as_deref() == Ok("1")
            || std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(focus::run_focus)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    if mode == "procedural" {
        let force_absent = std::env::var("SAI072_FORCE_NO_DEVICE").as_deref() == Ok("1");
        if let Err(l) = ensure_device(force_absent) {
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
        match std::panic::catch_unwind(AssertUnwindSafe(procedural::run_procedural)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                let l = Limitation::DeviceAbsentReal(panic_message(&e));
                println!("{}", limitation_json(&l));
                std::process::exit(2);
            }
        }
    }
    // Same guards as the probes, on every GPU mode.
    if let Err(l) = ensure_opaque(&default_specs()) {
        println!("{}", limitation_json(&l));
        std::process::exit(2);
    }
    let force_absent = std::env::var("SAI025_FORCE_NO_DEVICE").as_deref() == Ok("1");
    if let Err(l) = ensure_device(force_absent) {
        println!("{}", limitation_json(&l));
        std::process::exit(2);
    }
    let mode_owned = mode.clone();
    match std::panic::catch_unwind(AssertUnwindSafe(|| run_gpu_mode(&mode_owned))) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            // A real device failure (e.g. no adapter) surfaces here as an
            // explicit limitation, not as a verdict.
            let l = Limitation::DeviceAbsentReal(panic_message(&e));
            println!("{}", limitation_json(&l));
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_px(v: u32) -> [u8; 4] {
        // Mirrors the WGSL byte fraction -> unorm8 rounding.
        let b = |x: u32| ((f32::from(x as u8) / 255.0) * 255.0).round() as u8;
        [b(v & 0xff), b((v >> 8) & 0xff), b((v >> 16) & 0xff), 255]
    }

    #[test]
    fn u24le_roundtrip_is_exact_and_background_never_collides() {
        for v in [0u32, 1, 2, 3, 255, 256, 65_535, 1_000_000, 5_490_000, MAX_ACTOR_ID] {
            assert_eq!(decode24(&encode_px(v)), v, "v={v}");
        }
        // Background (0) differs from every actor ID by construction.
        for id in [SUBJECT_ID, PIER_ID, PIER2_ID] {
            assert_ne!(id, BACKGROUND_ID);
            assert!((1..=MAX_ACTOR_ID).contains(&id));
        }
    }

    #[test]
    fn partition_sums_to_isolated_without_double_counting() {
        let mut iso = vec![0u8; (W * H * 4) as usize];
        let mut full = vec![0u8; (W * H * 4) as usize];
        let put = |buf: &mut Vec<u8>, x: u32, y: u32, v: u32| {
            let i = ((y * W + x) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&encode_px(v));
        };
        // Subject silhouette: 5 px in a row; front IDs: 1,1,2,3,1.
        for (k, front) in [1u32, 1, 2, 3, 1].iter().enumerate() {
            put(&mut iso, 10 + k as u32, 20, SUBJECT_ID);
            put(&mut full, 10 + k as u32, 20, *front);
        }
        let m = partition(&iso, &full);
        assert_eq!(m.iso_px, 5);
        assert_eq!(m.vis_px, 3);
        assert_eq!(m.occ_by_pier, 1);
        assert_eq!(m.occ_by_pier2, 1);
        assert_eq!(m.vis_px + m.occ_by_pier + m.occ_by_pier2, m.iso_px);
        assert_eq!(m.unknown_iso + m.unknown_vis, 0);
    }

    #[test]
    fn failure_rule_mirrors_planner_precedence() {
        // iso/vis above the 3% screen minimum (5598 px), so only the rule
        // under test can fire.
        let base = PairMeasure {
            iso_px: 10_000,
            vis_px: 10_000,
            ..Default::default()
        };
        assert_eq!(failure_at_gpu(72, &base), None);
        let occluded = PairMeasure { vis_px: 8_000, ..base };
        assert_eq!(failure_at_gpu(72, &occluded), Some("occluded"));
        // Before the reveal window the same counts are not "occluded".
        assert_eq!(failure_at_gpu(50, &occluded), None);
        let early = PairMeasure { vis_px: 1_000, ..base };
        assert_eq!(failure_at_gpu(10, &early), Some("early_reveal"));
        let clipped = PairMeasure { clipped: true, ..base };
        assert_eq!(failure_at_gpu(72, &clipped), Some("clipped"));
        let empty = PairMeasure::default();
        assert_eq!(failure_at_gpu(72, &empty), Some("out_of_view"));
    }

    #[test]
    fn depth_decode_reports_centimetres() {
        // 5490 mm == 549 cm, the CPU F72@500 occlusion depth scale.
        let mut iso = vec![0u8; (W * H * 4) as usize];
        let mut full = vec![0u8; (W * H * 4) as usize];
        let mut depth = vec![0u8; (W * H * 4) as usize];
        let i = ((20 * W + 10) * 4) as usize;
        iso[i..i + 4].copy_from_slice(&encode_px(SUBJECT_ID));
        full[i..i + 4].copy_from_slice(&encode_px(PIER_ID));
        depth[i..i + 4].copy_from_slice(&encode_px(5490));
        assert_eq!(depth_min_cm(&iso, &full, &depth, PIER_ID), Some(549.0));
        assert_eq!(depth_min_cm(&iso, &full, &depth, PIER2_ID), None);
    }
}
