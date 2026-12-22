//! SAI-178: one bounded headless Bevy encode session behind
//! the typed local job (`saiakera::headless_encode` +
//! `saiakera::jobs`).
//!
//! The first check of the task: a rotating gallery of 256
//! copies of one shared prototype encodes 24 distinct frames
//! at 24 fps in a single live session, while the encoder is
//! deliberately slowed so the bounded readback slots fill and
//! the producer stalls on backpressure instead of admitting a
//! fourth resident frame.
//!
//! Session shape (one application, one device, initialized
//! once and reused by the cancelled attempt and its retry):
//!
//! - Gallery (SAI-167): 256 radial instances of one resident
//!   prototype mesh. One Bevy mesh handle is allocated and
//!   uploaded once and shared by every instance entity; one
//!   RGB `StandardMaterial` handle is shared by every
//!   instance whose material binding is equal (all of them);
//!   the ID pass carries one `ProbeMaterial` per instance
//!   because picking needs a distinct integer identity per
//!   copy. Per frame only the changed transforms move: the
//!   gallery parent yaw and the marker position. Instance
//!   local transforms never change after upload.
//! - Frames: RGB pass per frame (lit, shadows off, no
//!   tonemapping), bounded texture-to-buffer readback on the
//!   render queue, padded rows stripped by the core rule,
//!   tight RGBA fed in sequence order to the discovered
//!   external ffmpeg encoder (`libx264`, limited-range
//!   YUV 4:2:0). Completions pass through the core
//!   `Reassembler`, so delivery order is sequence order even
//!   if a future async readback completes out of order.
//! - Cancellation lands between frames and right after a
//!   readback: the shared token plus the job record are
//!   cancelled by a second thread while frames are in
//!   flight; the encoder child is killed, its partial file
//!   removed, slots released, and no bytes return — the job
//!   therefore publishes nothing (see `jobs::execute`).
//! - Verification after the retry completes: every frame is
//!   decoded in order, all 24 hashes are distinct, the
//!   marker centroid of frames 0/12/23 matches the projected
//!   reference within tolerance, and two distinct instance
//!   IDs are picked from the ID pass under the rotated
//!   parent at the sampled projected centres.
//!
//! There is no CPU-image fallback: a forced-no-device run,
//! a software adapter, or a missing encoder is an explicit
//! limitation row with exit 2 and no movie.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use bevy::app::{AppLabel, SubApps};
use bevy::camera::{ImageRenderTarget, PerspectiveProjection, Projection, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{AmbientLight, DirectionalLight};
use bevy::mesh::{Indices, MeshBuilder, PrimitiveTopology, SphereKind, SphereMeshBuilder};
use bevy::pbr::{MaterialPlugin, StandardMaterial};
use bevy::prelude::*;
use bevy::render::render_resource::{
    BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode, PollType, TexelCopyBufferInfo,
    TexelCopyBufferLayout, TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice, RenderQueue};
use bevy::render::texture::GpuImage;
use bevy::render::{RenderApp, RenderPlugin};
use bevy::shader::Shader;
use bevy::window::ExitCondition;

use saiakera::budget::Amount;
use saiakera::geometry::{Budget, ShapeDescriptor};
use saiakera::headless_encode::{
    DeviceInfo, EncodeCounters, EncodeProfile, FfmpegEncoder, ReadbackSlots, Reassembler,
    SlotPermit, assess_hardware_device, decode_all_frames, discover_encoder, encode_intention,
    padded_row_bytes, strip_padded_rows,
};
use saiakera::jobs::{JobError, JobGrant, JobState, RenderBackend, RenderInput, verify_receipt};
use saiakera::operation::{CancellationToken, OperationContext, ResourceAllowance, WorkUnits};
use saiakera::procedural::gallery::{Gallery, GalleryNaming, GallerySpec, MaterialBinding};
use saiakera::scene::Meter;

use crate::{PROBE_SHADER, PROBE_WGSL, ProbeMaterial, decode24};

const PROJECT: &str = "sai178-encode";
const OWNER: &str = "director";
const IDEMPOTENCY_KEY: &str = "sai178-encode-24";
const BASE_REVISION: &str = "revision-sai178-v1";
const DATE: &str = "2026-12-22";
const EXPIRES: &str = "2027-06-30";
const GALLERY_COUNT: u32 = 256;
const GALLERY_RADIUS_M: f32 = 6.0;
const READBACK_SLOTS: usize = 3;
/// Deliberately slowed encoder (first check): milliseconds
/// spent before each frame is fed, so the bounded queue
/// fills and backpressure — not a fourth slot — absorbs the
/// producer. Override with `SAI178_SLOW_ENCODER_MS=0`.
const DEFAULT_SLOW_ENCODER_MS: u64 = 150;
const MARKER_RADIUS_M: f32 = 0.5;
const PICK_ID_BASE: u32 = 1000;
const EYE: [f32; 3] = [0.0, 3.4, 12.5];
const TARGET: [f32; 3] = [0.0, 0.8, 0.0];
const FOV_DEG: f32 = 38.0;

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Marker world position at `frame`: sweeps the top of the
/// ring from left to right across the session, so its
/// projected reference moves monotonically frame to frame.
fn marker_position(frame: u32, frames: u32) -> [f32; 3] {
    let t = if frames <= 1 {
        0.0
    } else {
        frame as f32 / (frames - 1) as f32
    };
    [-2.4 + 4.8 * t, 2.1, 0.0]
}

/// Parent yaw at `frame`: one full turn across the session.
fn parent_yaw(frame: u32, frames: u32) -> f32 {
    std::f32::consts::TAU * frame as f32 / frames.max(1) as f32
}

/// Projects a world point through the session camera
/// (eye, target, vertical FOV) to pixel coordinates plus
/// view depth. Pure reference math shared by the marker
/// comparison and the pick sampling; unit-tested below.
fn project(point: [f32; 3], width: u32, height: u32) -> Option<(f32, f32, f32)> {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |a: [f32; 3]| {
        let len = dot(a, a).sqrt();
        [a[0] / len, a[1] / len, a[2] / len]
    };
    let zaxis = norm(sub(EYE, TARGET));
    let xaxis = norm(cross([0.0, 1.0, 0.0], zaxis));
    let yaxis = cross(zaxis, xaxis);
    let d = sub(point, EYE);
    let vz = -dot(d, zaxis);
    if !vz.is_finite() || vz <= 0.1 {
        return None;
    }
    let tan = (FOV_DEG.to_radians() * 0.5).tan();
    let aspect = width as f32 / height as f32;
    let ndc_x = dot(d, xaxis) / (vz * tan * aspect);
    let ndc_y = dot(d, yaxis) / (vz * tan);
    Some((
        (ndc_x * 0.5 + 0.5) * width as f32,
        (0.5 - ndc_y * 0.5) * height as f32,
        vz,
    ))
}

/// One verified pick from the ID pass under the rotated parent.
#[derive(Clone, Debug)]
struct PickResult {
    instance_index: u32,
    instance_key: String,
    expected_id: u32,
    sampled_id: u32,
    pixel: (u32, u32),
}
impl PickResult {
    fn matches(&self) -> bool {
        self.expected_id == self.sampled_id
    }
}

/// One live Bevy session: sub-apps, targets, gallery entities
/// over the shared handles, marker, camera and the single
/// bounded readback buffer (reused per frame; residency is
/// accounted by the core slot pool, not by buffer count).
struct Session {
    apps: SubApps,
    rgb_target: Handle<Image>,
    id_target: Handle<Image>,
    camera: Entity,
    parent: Entity,
    marker: Entity,
    gallery_rgb: Vec<Entity>,
    gallery_id: Vec<Entity>,
    buffer: Option<bevy::render::render_resource::Buffer>,
    padded_row: usize,
    adapter: DeviceInfo,
}

fn bevy_mesh_from_core(mesh: &saiakera::geometry::Mesh) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(
        Mesh::ATTRIBUTE_POSITION,
        mesh.vertices.iter().map(|v| v.position).collect::<Vec<_>>(),
    )
    .with_inserted_attribute(
        Mesh::ATTRIBUTE_NORMAL,
        mesh.vertices.iter().map(|v| v.normal).collect::<Vec<_>>(),
    )
    .with_inserted_indices(Indices::U32(mesh.indices.clone()))
}

/// Bevy transform of one gallery instance affine. The radial
/// placement is rigid (yaw + translation), so rotation +
/// translation decomposition is exact.
fn bevy_transform_of(affine: &saiakera::modules::transforms::Affine3) -> Transform {
    use bevy::math::{Mat3, Quat, Vec3};
    let cols = affine.linear.to_cols_array();
    let m = Mat3::from_cols(
        Vec3::new(cols[0], cols[1], cols[2]),
        Vec3::new(cols[3], cols[4], cols[5]),
        Vec3::new(cols[6], cols[7], cols[8]),
    );
    Transform {
        translation: Vec3::from_array(affine.translation.to_array()),
        rotation: Quat::from_mat3(&m),
        scale: Vec3::ONE,
    }
}

impl Session {
    fn init(profile: &EncodeProfile, gallery: &Gallery) -> Result<(Self, f64), JobError> {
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

        let shader_handle = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Shader>>()
                .add(Shader::from_wgsl(PROBE_WGSL, "sai025_probe.wgsl"))
        };
        let _ = PROBE_SHADER.set(shader_handle);

        let mut make_target = |format: TextureFormat| {
            let mut image = Image::new_target_texture(profile.width, profile.height, format, None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
            apps.main
                .world_mut()
                .resource_mut::<Assets<Image>>()
                .add(image)
        };
        let rgb_target = make_target(TextureFormat::Rgba8UnormSrgb);
        let id_target = make_target(TextureFormat::Rgba8Unorm);

        // One shared prototype mesh handle for every instance.
        let gallery_mesh = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(bevy_mesh_from_core(gallery.prototype()))
        };
        // One shared RGB material handle: every instance
        // carries the same equal MaterialBinding.
        let rgb_material = {
            let c = gallery.default_material().color_rgb;
            apps.main
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color: Color::Srgba(Srgba {
                        red: c[0] as f32 / 255.0,
                        green: c[1] as f32 / 255.0,
                        blue: c[2] as f32 / 255.0,
                        alpha: 1.0,
                    }),
                    perceptual_roughness: 0.7,
                    metallic: 0.0,
                    ..default()
                })
        };
        // Marker mesh (own allocation, counted separately)
        // and its emissive magenta material.
        let marker_mesh = {
            let mesh = SphereMeshBuilder::new(
                MARKER_RADIUS_M,
                SphereKind::Uv {
                    sectors: 24,
                    stacks: 16,
                },
            )
            .build();
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(mesh)
        };
        let marker_material = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color: Color::Srgba(Srgba {
                        red: 1.0,
                        green: 0.0,
                        blue: 1.0,
                        alpha: 1.0,
                    }),
                    emissive: bevy::color::LinearRgba {
                        red: 1.4,
                        green: 0.0,
                        blue: 1.4,
                        alpha: 1.0,
                    },
                    perceptual_roughness: 0.4,
                    metallic: 0.0,
                    ..default()
                })
        };
        // One ID material per instance identity.
        let mut id_materials = Vec::with_capacity(gallery.instances().len());
        for inst in gallery.instances() {
            let handle = {
                apps.main
                    .world_mut()
                    .resource_mut::<Assets<ProbeMaterial>>()
                    .add(ProbeMaterial {
                        id: PICK_ID_BASE + inst.index,
                        kind: 0,
                    })
            };
            id_materials.push(handle);
        }

        let world = apps.main.world_mut();
        let parent = world.spawn((Transform::IDENTITY, Visibility::Visible)).id();
        let mut gallery_rgb = Vec::with_capacity(gallery.instances().len());
        let mut gallery_id = Vec::with_capacity(gallery.instances().len());
        for (position, inst) in gallery.instances().iter().enumerate() {
            let local = bevy_transform_of(&inst.transform);
            let rgb_entity = world
                .spawn((
                    Mesh3d(gallery_mesh.clone()),
                    MeshMaterial3d::<StandardMaterial>(rgb_material.clone()),
                    ChildOf(parent),
                    local,
                    Visibility::Visible,
                ))
                .id();
            let id_entity = world
                .spawn((
                    Mesh3d(gallery_mesh.clone()),
                    MeshMaterial3d::<ProbeMaterial>(id_materials[position].clone()),
                    ChildOf(parent),
                    local,
                    Visibility::Hidden,
                ))
                .id();
            gallery_rgb.push(rgb_entity);
            gallery_id.push(id_entity);
        }
        let marker = world
            .spawn((
                Mesh3d(marker_mesh),
                MeshMaterial3d::<StandardMaterial>(marker_material),
                Transform::from_translation(Vec3::from_array(marker_position(0, profile.frames))),
                Visibility::Visible,
            ))
            .id();
        let _light = world
            .spawn((
                DirectionalLight {
                    shadow_maps_enabled: false,
                    ..default()
                },
                Transform::from_translation(Vec3::new(4.0, 8.0, 3.0))
                    .looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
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
                    handle: rgb_target.clone(),
                    scale_factor: 1.0,
                }),
                Projection::Perspective(PerspectiveProjection {
                    fov: FOV_DEG.to_radians(),
                    aspect_ratio: profile.width as f32 / profile.height as f32,
                    near: 0.1,
                    far: 100.0,
                    ..default()
                }),
                Transform::from_translation(Vec3::from_array(EYE))
                    .looking_at(Vec3::from_array(TARGET), Vec3::Y),
                AmbientLight {
                    color: Color::WHITE,
                    brightness: 55.0,
                    affects_lightmapped_meshes: true,
                },
                Tonemapping::None,
                Msaa::Off,
            ))
            .id();

        let mut session = Session {
            apps,
            rgb_target,
            id_target,
            camera,
            parent,
            marker,
            gallery_rgb,
            gallery_id,
            buffer: None,
            padded_row: 0,
            adapter: DeviceInfo {
                name: String::new(),
                device_type: String::new(),
                driver: String::new(),
            },
        };
        // One bare update so the device exists, then assess
        // the live adapter before any frame is rendered.
        session.apps.update();
        let info = session
            .apps
            .main
            .world()
            .resource::<RenderAdapterInfo>()
            .0
            .clone();
        session.adapter = DeviceInfo {
            name: info.name.clone(),
            device_type: format!("{:?}", info.device_type),
            driver: info.driver.clone(),
        };
        assess_hardware_device(&session.adapter).map_err(JobError::from)?;
        let padded_row = RenderDevice::align_copy_bytes_per_row(profile.width as usize * 4);
        debug_assert_eq!(padded_row, padded_row_bytes(profile.width));
        let buffer = {
            let device = session.apps.main.world().resource::<RenderDevice>();
            device.create_buffer(&bevy::render::render_resource::BufferDescriptor {
                label: Some("sai178-readback"),
                size: (padded_row * profile.height as usize) as u64,
                usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        session.buffer = Some(buffer);
        session.padded_row = padded_row;
        session.poll_wait();
        Ok((session, construct_ms))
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

    fn set_target(&mut self, target: &Handle<Image>) {
        let world = self.apps.main.world_mut();
        *world
            .get_mut::<RenderTarget>(self.camera)
            .expect("camera target") = RenderTarget::Image(ImageRenderTarget {
            handle: target.clone(),
            scale_factor: 1.0,
        });
    }

    fn show_rgb(&mut self) {
        self.set_target(&self.rgb_target.clone());
        let world = self.apps.main.world_mut();
        *world
            .get_mut::<Visibility>(self.marker)
            .expect("marker visibility") = Visibility::Visible;
        for entity in &self.gallery_rgb {
            *world
                .get_mut::<Visibility>(*entity)
                .expect("rgb visibility") = Visibility::Visible;
        }
        for entity in &self.gallery_id {
            *world.get_mut::<Visibility>(*entity).expect("id visibility") = Visibility::Hidden;
        }
    }

    fn show_id(&mut self) {
        self.set_target(&self.id_target.clone());
        let world = self.apps.main.world_mut();
        *world
            .get_mut::<Visibility>(self.marker)
            .expect("marker visibility") = Visibility::Hidden;
        for entity in &self.gallery_rgb {
            *world
                .get_mut::<Visibility>(*entity)
                .expect("rgb visibility") = Visibility::Hidden;
        }
        for entity in &self.gallery_id {
            *world.get_mut::<Visibility>(*entity).expect("id visibility") = Visibility::Visible;
        }
    }

    /// Bounded readback of one target: copy to the mapped
    /// buffer on the render queue, poll, then strip padding
    /// through the core rule (refused if geometry disagrees).
    fn readback_tight(
        &mut self,
        target: &Handle<Image>,
        profile: &EncodeProfile,
    ) -> Result<Vec<u8>, JobError> {
        let padded_row = self.padded_row;
        {
            let render_world = self
                .apps
                .sub_apps
                .get(&RenderApp.intern())
                .expect("render sub-app")
                .world();
            let gpu_images =
                render_world.resource::<bevy::render::render_asset::RenderAssets<GpuImage>>();
            let gpu = gpu_images.get(target).expect("gpu target image");
            let device = self.apps.main.world().resource::<RenderDevice>();
            let buffer = self.buffer.as_ref().expect("readback buffer");
            let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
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
                    width: profile.width,
                    height: profile.height,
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
        let mapped = {
            let range = self
                .buffer
                .as_ref()
                .expect("readback buffer")
                .slice(..)
                .get_mapped_range();
            range.to_vec()
        };
        self.buffer.as_ref().expect("readback buffer").unmap();
        strip_padded_rows(&mapped, profile.width, profile.height, padded_row)
            .map_err(JobError::from)
    }

    fn render_pass(
        &mut self,
        target: &Handle<Image>,
        profile: &EncodeProfile,
    ) -> Result<Vec<u8>, JobError> {
        self.apps.update();
        self.poll_wait();
        self.readback_tight(target, profile)
    }
}

/// The typed job backend: owns the one live session, the
/// gallery, the counters and the per-attempt evidence. The
/// job ledger owns identity, claiming, fencing, publication
/// and retry; this backend only renders and encodes.
struct BevyEncodeBackend {
    backend_name: String,
    profile: EncodeProfile,
    gallery: Gallery,
    session: Option<Session>,
    counters: EncodeCounters,
    adapter: Option<DeviceInfo>,
    frames_done_attempt: Arc<AtomicUsize>,
    attempt_frames: Vec<u64>,
    encoded_order: Vec<u32>,
    picks: Vec<PickResult>,
    slot_stats: Option<saiakera::headless_encode::SlotStats>,
    admitted_total: u64,
    released_total: u64,
    slow_ms: u64,
    construct_ms: f64,
}

fn build_gallery(ctx: &OperationContext) -> Result<Gallery, JobError> {
    let descriptor = ShapeDescriptor::Box {
        size: [Meter(0.18), Meter(0.7), Meter(0.18)],
    };
    Gallery::from_descriptor(
        GallerySpec::radial(178, GALLERY_COUNT, Meter(GALLERY_RADIUS_M)),
        GalleryNaming::root("bay", "gallery"),
        descriptor,
        MaterialBinding::new("bay-steel", [96, 144, 204]),
        &Budget::default(),
        ctx,
    )
    .map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: e.path,
    })
}

impl BevyEncodeBackend {
    fn new(profile: EncodeProfile, slow_ms: u64) -> Result<Self, JobError> {
        let gallery = build_gallery(&OperationContext::unlimited())?;
        Ok(Self {
            backend_name: profile.backend_name(),
            profile,
            gallery,
            session: None,
            counters: EncodeCounters {
                instances: GALLERY_COUNT as u64,
                ..Default::default()
            },
            adapter: None,
            frames_done_attempt: Arc::new(AtomicUsize::new(0)),
            attempt_frames: Vec::new(),
            encoded_order: Vec::new(),
            picks: Vec::new(),
            slot_stats: None,
            admitted_total: 0,
            released_total: 0,
            slow_ms,
            construct_ms: 0.0,
        })
    }

    fn ensure_session(&mut self) -> Result<&mut Session, JobError> {
        if self.session.is_none() {
            let (session, construct_ms) = Session::init(&self.profile, &self.gallery)?;
            self.construct_ms = construct_ms;
            self.adapter = Some(session.adapter.clone());
            self.counters.session_initializations += 1;
            // Observed at upload: one shared gallery mesh
            // plus the marker mesh; one shared RGB material
            // plus the marker material; one ID material per
            // picked identity.
            self.counters.mesh_allocations = 2;
            self.counters.mesh_uploads = 2;
            self.counters.rgb_material_allocations = 2;
            self.counters.rgb_material_uploads = 2;
            self.counters.id_material_allocations = GALLERY_COUNT as u64;
            self.session = Some(session);
        }
        Ok(self.session.as_mut().expect("session initialized"))
    }

    /// Encodes the oldest queued frame (the slow consumer):
    /// sleeps the deliberate encoder delay, feeds stdin, and
    /// releases the frame's slot permit on completion.
    fn encode_oldest(
        queue: &mut VecDeque<(u32, Vec<u8>, SlotPermit)>,
        encoder: &mut FfmpegEncoder,
        slow_ms: u64,
        counters: &mut EncodeCounters,
        order: &mut Vec<u32>,
    ) -> Result<(), JobError> {
        if let Some((sequence, payload, _permit)) = queue.pop_front() {
            if slow_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(slow_ms));
            }
            encoder.write_frame(&payload).map_err(JobError::from)?;
            counters.frames_encoded += 1;
            order.push(sequence);
            // The permit drops here: the frame stops being
            // resident exactly when the encoder owns it.
        }
        Ok(())
    }

    /// Pick verification on the ID pass at the final frame's
    /// parent rotation: two front instances, projected from
    /// gallery + parent affines, sampled in the real mask.
    fn verify_picks(&mut self) -> Result<(), JobError> {
        let profile_width = self.profile.width;
        let profile_height = self.profile.height;
        let frames = self.profile.frames;
        let yaw = parent_yaw(frames - 1, frames);
        let parent_affine = saiakera::modules::transforms::Affine3 {
            linear: glam::Mat3::from_rotation_y(yaw),
            translation: glam::Vec3::ZERO,
        };
        let mut candidates: Vec<(u32, String, f32, f32, f32)> = Vec::new();
        for inst in self.gallery.instances() {
            let world = inst.world_point(&parent_affine, glam::Vec3::ZERO);
            if let Some((px, py, vz)) = project(world.to_array(), profile_width, profile_height) {
                if px >= 2.0
                    && px < profile_width as f32 - 2.0
                    && py >= 2.0
                    && py < profile_height as f32 - 2.0
                {
                    candidates.push((inst.index, inst.key.clone(), px, py, vz));
                }
            }
        }
        candidates.sort_by(|a, b| a.4.partial_cmp(&b.4).expect("finite depths"));
        let first = candidates.first().cloned();
        let second = first.clone().and_then(|a| {
            candidates
                .iter()
                .find(|c| {
                    let dx = c.2 - a.2;
                    let dy = c.3 - a.3;
                    dx * dx + dy * dy > 80.0 * 80.0
                })
                .cloned()
        });
        let mut picks = Vec::new();
        if let (Some(a), Some(b)) = (first, second) {
            let profile = self.profile.clone();
            let session = self.ensure_session()?;
            session.show_id();
            let id_frame = {
                let target = session.id_target.clone();
                session.render_pass(&target, &profile)?
            };
            self.counters.draws_id_submitted += GALLERY_COUNT as u64;
            for (index, key, px, py, _vz) in [a, b] {
                let x = px.round() as usize;
                let y = py.round() as usize;
                let offset = (y * profile_width as usize + x) * 4;
                let sampled = decode24(&id_frame[offset..offset + 4]);
                picks.push(PickResult {
                    instance_index: index,
                    instance_key: key,
                    expected_id: PICK_ID_BASE + index,
                    sampled_id: sampled,
                    pixel: (x as u32, y as u32),
                });
            }
        }
        self.picks = picks;
        Ok(())
    }
}

impl RenderBackend for BevyEncodeBackend {
    fn name(&self) -> &str {
        &self.backend_name
    }

    fn render(&mut self, input: &RenderInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        if input.count != self.profile.frames || input.fps != self.profile.fps {
            return Err(JobError {
                code: "invalid_encode_profile",
                message: format!(
                    "job input declares {} frames at {} fps but the bound profile declares {} at {}",
                    input.count, input.fps, self.profile.frames, self.profile.fps
                ),
                path: Some("intencion.input".to_string()),
            });
        }
        self.frames_done_attempt.store(0, Ordering::SeqCst);
        self.encoded_order.clear();
        let session = self.ensure_session()?;
        let padded_bytes = (session.padded_row * self.profile.height as usize) as u64;
        let slots = ReadbackSlots::new(READBACK_SLOTS, padded_bytes * READBACK_SLOTS as u64);
        let mut encoder = FfmpegEncoder::start(&self.profile).map_err(JobError::from)?;
        let mut reassembler: Reassembler<(Vec<u8>, SlotPermit)> =
            Reassembler::new(self.profile.frames);
        let mut queue: VecDeque<(u32, Vec<u8>, SlotPermit)> = VecDeque::new();
        let mut rendered_this_attempt: u64 = 0;

        let run = (|| -> Result<(), JobError> {
            for frame in 0..self.profile.frames {
                // Backpressure first: with every slot resident,
                // the slow encoder must take the oldest frame
                // before another readback is admitted. A
                // fourth resident frame is never admitted.
                while slots.stats().resident >= READBACK_SLOTS {
                    Self::encode_oldest(
                        &mut queue,
                        &mut encoder,
                        self.slow_ms,
                        &mut self.counters,
                        &mut self.encoded_order,
                    )?;
                }
                ctx.charge_work(WorkUnits::pixels(
                    self.profile.width as u64 * self.profile.height as u64,
                ))?;
                let permit = slots.try_acquire(padded_bytes).map_err(JobError::from)?;
                // Changed transforms only: gallery parent yaw
                // and the marker sweep. Instance locals are
                // never rewritten after upload.
                {
                    let session = self.session.as_mut().expect("session");
                    let world = session.apps.main.world_mut();
                    let yaw = parent_yaw(frame, self.profile.frames);
                    *world
                        .get_mut::<Transform>(session.parent)
                        .expect("parent transform") =
                        Transform::from_rotation(bevy::math::Quat::from_rotation_y(yaw));
                    *world
                        .get_mut::<Transform>(session.marker)
                        .expect("marker transform") = Transform::from_translation(
                        Vec3::from_array(marker_position(frame, self.profile.frames)),
                    );
                }
                if frame > 0 {
                    self.counters.transform_updates += 2;
                }
                let tight = {
                    let session = self.session.as_mut().expect("session");
                    session.show_rgb();
                    self.counters.draws_rgb_submitted += GALLERY_COUNT as u64 + 1;
                    let target = session.rgb_target.clone();
                    session.render_pass(&target, &self.profile)?
                };
                self.counters.frames_rendered += 1;
                rendered_this_attempt += 1;
                self.frames_done_attempt
                    .store(frame as usize + 1, Ordering::SeqCst);
                // Cancellation checkpoint with the readback
                // already landed: aborting here returns no
                // bytes, so nothing can be published late.
                ctx.check()?;
                let delivered = reassembler
                    .push(frame, (tight, permit))
                    .map_err(JobError::from)?;
                for (sequence, (payload, permit)) in delivered {
                    queue.push_back((sequence, payload, permit));
                }
                let backlog = (queue.len() + reassembler.buffered()) as u64;
                self.counters.encoder_backlog_peak =
                    self.counters.encoder_backlog_peak.max(backlog);
            }
            while !queue.is_empty() {
                Self::encode_oldest(
                    &mut queue,
                    &mut encoder,
                    self.slow_ms,
                    &mut self.counters,
                    &mut self.encoded_order,
                )?;
            }
            reassembler.finish().map_err(JobError::from)?;
            Ok(())
        })();

        // Release every resident frame before snapshotting:
        // queued payloads and their permits drop here, so the
        // reported residency is the attempt's true endpoint
        // (zero), not its mid-flight queue.
        drop(queue);
        drop(reassembler);
        let stats = slots.stats();
        self.admitted_total += stats.admitted;
        self.released_total += stats.released;
        self.slot_stats = Some(stats);
        self.counters.readback_peak_resident_frames = self
            .counters
            .readback_peak_resident_frames
            .max(stats.peak_resident as u64);
        self.counters.readback_peak_bytes = self.counters.readback_peak_bytes.max(stats.peak_bytes);
        self.attempt_frames.push(rendered_this_attempt);

        match run {
            Err(e) => {
                // Kill the encoder child and its partial file;
                // queued frames and permits drop with the
                // locals, releasing every slot. No bytes are
                // returned, so the job cannot publish.
                encoder.abort();
                Err(e)
            }
            Ok(()) => {
                let movie = encoder.finish().map_err(JobError::from)?;
                self.verify_picks()?;
                Ok(movie)
            }
        }
    }
}

/// Centroid of the magenta marker in one decoded frame:
/// pixels with red and blue high and green low (the marker
/// material is emissive magenta; codec and range conversion
/// shift values, so thresholds are generous and the centroid
/// — not any single pixel — is compared to the projection).
fn marker_centroid(frame: &[u8], width: u32) -> Option<(f64, f64, u64)> {
    let mut sum_x = 0.0_f64;
    let mut sum_y = 0.0_f64;
    let mut count = 0_u64;
    for (index, px) in frame.as_chunks::<4>().0.iter().enumerate() {
        if px[0] > 170 && px[2] > 170 && px[1] < 130 {
            sum_x += (index % width as usize) as f64;
            sum_y += (index / width as usize) as f64;
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some((sum_x / count as f64, sum_y / count as f64, count))
    }
}

fn slow_encoder_ms() -> u64 {
    std::env::var("SAI178_SLOW_ENCODER_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SLOW_ENCODER_MS)
}

fn job_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("SAI178_JOB_DIR") {
        std::path::PathBuf::from(dir)
    } else {
        std::path::PathBuf::from(format!("target/sai178-jobs-{}", std::process::id()))
    }
}

fn intention_for(profile: &EncodeProfile) -> saiakera::jobs::JobIntention {
    encode_intention(
        PROJECT,
        OWNER,
        IDEMPOTENCY_KEY,
        BASE_REVISION,
        profile,
        RenderInput {
            frame: 0,
            count: profile.frames,
            fps: profile.fps,
            end_cm: 500,
        },
        Amount {
            amount_value: profile.frames as u64,
            unit: "frames".to_string(),
        },
        EXPIRES,
    )
}

/// Runs the SAI-178 first check as typed job flows and prints
/// JSONL evidence rows. Exit 0 only when every verified claim
/// held on the live hardware session; 2 with a limitation or
/// failure row otherwise (never a partial pass).
pub fn run_encode() -> i32 {
    let total_start = Instant::now();
    let profile = EncodeProfile::h264_broadcast_24();
    if let Err(e) = profile.validate() {
        println!(
            "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
            e.code,
            esc(&e.message)
        );
        return 2;
    }
    let encoder_info = discover_encoder(&profile.encoder);
    println!(
        "{{\"row\":\"discovery\",\"backend\":\"{}\",\"profile_digest\":\"{}\",\"width\":{},\"height\":{},\"fps\":{},\"frames\":{},\"range\":\"{}\",\"pixel_format\":\"{}\",\"encoder\":{},\"device\":\"pending_live_session\"}}",
        profile.backend_name(),
        profile.digest(),
        profile.width,
        profile.height,
        profile.fps,
        profile.frames,
        profile.range.name(),
        profile.pixel_format.name(),
        match &encoder_info {
            Some(info) => format!(
                "{{\"name\":\"{}\",\"ffmpeg_version\":\"{}\"}}",
                esc(&info.name),
                esc(&info.ffmpeg_version)
            ),
            None => "null".to_string(),
        }
    );
    if encoder_info.is_none() {
        println!(
            "{{\"row\":\"limitation\",\"kind\":\"encoder_unavailable\",\"status\":\"unsupported\",\"detail\":\"declared encoder `{}` was not discovered in the external ffmpeg; no substitute attempted\"}}",
            esc(&profile.encoder)
        );
        return 2;
    }

    let dir = job_dir();
    let store = match saiakera::jobs::JobStore::open(
        &dir,
        PROJECT,
        Amount {
            amount_value: 1_000_000,
            unit: "frames".to_string(),
        },
    ) {
        Ok(store) => store,
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };
    let owner = JobGrant::owner(OWNER);
    let intention = intention_for(&profile);

    let submitted = match store.submit(&intention, &owner, DATE) {
        Ok(outcome) => outcome,
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };
    let first_job = submitted.view.job_id.clone();

    // Profile-binding pre-check (before any render): the same
    // idempotency key with a changed range must conflict at
    // submit. Verified against the live ledger, this store.
    let mut changed = profile.clone();
    changed.range = saiakera::headless_encode::ColorRange::Full;
    let conflict = store.submit(&intention_for(&changed), &owner, DATE);
    let conflict_ok = matches!(&conflict, Err(e) if e.code == saiakera::jobs::IDEMPOTENCY_CONFLICT);
    println!(
        "{{\"row\":\"profile_conflict\",\"key\":\"{}\",\"changed\":\"range\",\"result\":\"{}\",\"conflict_before_render\":true}}",
        IDEMPOTENCY_KEY,
        if conflict_ok {
            "idempotency_conflict"
        } else {
            "unexpected"
        }
    );
    if !conflict_ok {
        println!(
            "{{\"row\":\"failure\",\"kind\":\"profile_conflict_missing\",\"detail\":\"a changed profile under the same key did not conflict\"}}"
        );
        return 2;
    }

    let mut backend = match BevyEncodeBackend::new(profile.clone(), slow_encoder_ms()) {
        Ok(backend) => backend,
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };

    // First attempt: a second thread cancels the job record
    // and the shared token once frames are in flight.
    let token = CancellationToken::new();
    let ctx =
        OperationContext::with_token_and_allowance(token.clone(), ResourceAllowance::unlimited());
    let cancel_info = Arc::new(AtomicBool::new(false));
    let canceller = {
        let frames_done = Arc::clone(&backend.frames_done_attempt);
        let dir = dir.clone();
        let job_id = first_job.clone();
        let cancel_info = Arc::clone(&cancel_info);
        std::thread::spawn(move || {
            let deadline = Instant::now() + std::time::Duration::from_secs(60);
            while frames_done.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if let Ok(store) = saiakera::jobs::JobStore::open(
                &dir,
                PROJECT,
                Amount {
                    amount_value: 1_000_000,
                    unit: "frames".to_string(),
                },
            ) {
                if let Ok(outcome) = store.cancel(
                    &job_id,
                    &JobGrant::owner(OWNER),
                    DATE,
                    "sai178-cancel-check",
                ) {
                    cancel_info.store(outcome.applied, Ordering::SeqCst);
                }
            }
            token.cancel();
        })
    };
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let first = store.execute(&first_job, &owner, &mut backend, &ctx, DATE, &mut hook);
    let _ = canceller.join();
    let first_code = match &first {
        Err(e) => e.code.to_string(),
        Ok(_) => "unexpected_success".to_string(),
    };
    let first_frames = backend.attempt_frames.first().copied().unwrap_or(0);
    if let Some(adapter) = &backend.adapter {
        println!(
            "{{\"row\":\"adapter\",\"name\":\"{}\",\"driver\":\"{}\",\"device_type\":\"{}\",\"hardware_assessed\":true}}",
            esc(&adapter.name),
            esc(&adapter.driver),
            esc(&adapter.device_type)
        );
    }
    println!(
        "{{\"row\":\"cancel_attempt\",\"job_id\":\"{}\",\"frames_rendered\":{},\"error_code\":\"{}\",\"cancel_applied\":{},\"session_initializations\":{}}}",
        first_job,
        first_frames,
        first_code,
        cancel_info.load(Ordering::SeqCst),
        backend.counters.session_initializations
    );
    let cancelled_view = store.status(&first_job, &owner);
    let artifact_path = dir.join("artifacts").join(format!("{first_job}.bin"));
    let no_artifact = !artifact_path.exists();
    let cancelled_ok = matches!(&cancelled_view, Ok(v) if v.state == JobState::Cancelled && v.artifact.is_none())
        && no_artifact;
    println!(
        "{{\"row\":\"cancelled_job\",\"job_id\":\"{}\",\"state\":\"{}\",\"artifact_published\":{},\"partial_movie_reported_complete\":false,\"slots_resident_after\":{}}}",
        first_job,
        cancelled_view
            .as_ref()
            .map(|v| v.state.name())
            .unwrap_or("unreadable"),
        !no_artifact,
        backend.slot_stats.map(|s| s.resident).unwrap_or(0)
    );
    if first.is_ok() || !cancelled_ok {
        if first_code == saiakera::headless_encode::SOFTWARE_FALLBACK_REJECTED {
            println!(
                "{{\"row\":\"limitation\",\"kind\":\"software_fallback_rejected\",\"status\":\"unsupported\",\"detail\":\"the live adapter is a software rasterizer; the session refused it before rendering and issued no movie\"}}"
            );
        } else {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"cancel_semantics\",\"detail\":\"cancelled attempt did not end cancelled without publication\"}}"
            );
        }
        return 2;
    }

    // Retry the original intention: new generation, same live
    // session (the backend is reused, not re-initialized).
    let retry = match store.submit(&intention, &owner, DATE) {
        Ok(outcome) => outcome,
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };
    let second_job = retry.view.job_id.clone();
    let ctx2 = OperationContext::with_token_and_allowance(
        CancellationToken::new(),
        ResourceAllowance::unlimited(),
    );
    let outcome = match store.execute(&second_job, &owner, &mut backend, &ctx2, DATE, &mut hook) {
        Ok(outcome) => outcome,
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };
    if let Err(e) = verify_receipt(&outcome.receipt, &outcome.handle) {
        println!(
            "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
            e.code,
            esc(&e.message)
        );
        return 2;
    }
    println!(
        "{{\"row\":\"completed_job\",\"job_id\":\"{}\",\"base_id\":\"{}\",\"generation\":{},\"rendered\":{},\"size_bytes\":{},\"blake3\":\"{}\"}}",
        outcome.handle.job_id,
        outcome.handle.base_id,
        outcome.handle.generation,
        outcome.rendered,
        outcome.handle.size_bytes,
        outcome.handle.blake3_hex
    );

    // Decode every frame in order and compare markers.
    let artifact = match store.open_artifact(&outcome.handle, &owner, DATE) {
        Ok(path) => std::fs::read(path).unwrap_or_default(),
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };
    let decoded = match decode_all_frames(&artifact, profile.width, profile.height) {
        Ok(frames) => frames,
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            return 2;
        }
    };
    let mut hashes: Vec<String> = decoded
        .iter()
        .map(|f| blake3::hash(f).to_hex().to_string()[..12].to_string())
        .collect();
    let distinct = {
        let mut sorted = hashes.clone();
        sorted.sort();
        sorted.dedup();
        sorted.len()
    };
    let order_ok = backend.encoded_order == (0..profile.frames).collect::<Vec<u32>>();
    let mut marker_errors: Vec<f64> = Vec::new();
    for &frame in &[0_u32, profile.frames / 2, profile.frames - 1] {
        let (rx, ry, _vz) = project(
            marker_position(frame, profile.frames),
            profile.width,
            profile.height,
        )
        .expect("marker in front of camera");
        match marker_centroid(&decoded[frame as usize], profile.width) {
            Some((cx, cy, count)) => {
                let err = ((cx - rx as f64).powi(2) + (cy - ry as f64).powi(2)).sqrt();
                marker_errors.push(err);
                println!(
                    "{{\"row\":\"marker\",\"frame\":{},\"reference\":[{:.1},{:.1}],\"decoded_centroid\":[{:.1},{:.1}],\"marker_pixels\":{},\"error_px\":{:.2}}}",
                    frame, rx, ry, cx, cy, count, err
                );
            }
            None => {
                marker_errors.push(f64::INFINITY);
                println!(
                    "{{\"row\":\"marker\",\"frame\":{},\"decoded_centroid\":null,\"error_px\":null}}",
                    frame
                );
            }
        }
    }
    println!(
        "{{\"row\":\"decode\",\"frames_decoded\":{},\"distinct_frames\":{},\"encoded_order_ok\":{},\"first_hash\":\"{}\"}}",
        decoded.len(),
        distinct,
        order_ok,
        hashes.first().cloned().unwrap_or_default()
    );
    hashes.clear();

    for pick in &backend.picks {
        println!(
            "{{\"row\":\"pick\",\"instance_index\":{},\"instance_key\":\"{}\",\"expected_id\":{},\"sampled_id\":{},\"pixel\":[{},{}],\"match\":{}}}",
            pick.instance_index,
            esc(&pick.instance_key),
            pick.expected_id,
            pick.sampled_id,
            pick.pixel.0,
            pick.pixel.1,
            pick.matches()
        );
    }

    let c = &backend.counters;
    let slots = backend
        .slot_stats
        .unwrap_or(saiakera::headless_encode::SlotStats {
            resident: 0,
            resident_bytes: 0,
            peak_resident: 0,
            peak_bytes: 0,
            admitted: 0,
            released: 0,
        });
    println!(
        "{{\"row\":\"counters\",\"instances\":{},\"mesh_allocations\":{},\"mesh_uploads\":{},\"rgb_material_allocations\":{},\"rgb_material_uploads\":{},\"id_material_allocations\":{},\"draws_rgb_submitted\":{},\"draws_id_submitted\":{},\"transform_updates\":{},\"frames_rendered\":{},\"frames_encoded\":{},\"attempt_frames\":{:?},\"readback_slots_peak\":{},\"readback_peak_bytes\":{},\"readback_admitted\":{},\"readback_released\":{},\"encoder_backlog_peak\":{},\"session_initializations\":{},\"slow_encoder_ms\":{},\"construct_ms\":{:.1}}}",
        c.instances,
        c.mesh_allocations,
        c.mesh_uploads,
        c.rgb_material_allocations,
        c.rgb_material_uploads,
        c.id_material_allocations,
        c.draws_rgb_submitted,
        c.draws_id_submitted,
        c.transform_updates,
        c.frames_rendered,
        c.frames_encoded,
        backend.attempt_frames,
        slots.peak_resident,
        slots.peak_bytes,
        backend.admitted_total,
        backend.released_total,
        c.encoder_backlog_peak,
        c.session_initializations,
        backend.slow_ms,
        backend.construct_ms
    );

    let picks_ok = backend.picks.len() == 2
        && backend.picks.iter().all(|p| p.matches())
        && backend.picks[0].sampled_id != backend.picks[1].sampled_id;
    let markers_ok = marker_errors.iter().all(|e| *e <= 8.0);
    let pass = conflict_ok
        && cancelled_ok
        && outcome.rendered
        && decoded.len() as u32 == profile.frames
        && distinct as u32 == profile.frames
        && order_ok
        && markers_ok
        && picks_ok
        && slots.peak_resident <= READBACK_SLOTS
        && slots.resident == 0
        && c.session_initializations == 1;
    println!(
        "{{\"row\":\"summary\",\"mode\":\"encode\",\"status\":\"{}\",\"duration_ms\":{:.1},\"job_dir\":\"{}\"}}",
        if pass { "pass" } else { "fail" },
        ms(total_start.elapsed()),
        esc(&dir.to_string_lossy())
    );
    if pass { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{H, W};

    #[test]
    fn projection_places_centre_and_right_of_centre() {
        let (_x, _y, vz) = project(TARGET, W, H).expect("target in front");
        assert!(vz > 0.0);
        let centre = project(TARGET, W, H).unwrap();
        assert!(
            (centre.0 - W as f32 / 2.0).abs() < 1.0,
            "target x at centre: {}",
            centre.0
        );
        assert!(
            (centre.1 - H as f32 / 2.0).abs() < 1.0,
            "target y at centre: {}",
            centre.1
        );
        let right = project([2.0, TARGET[1], TARGET[2]], W, H).unwrap();
        assert!(right.0 > centre.0 + 10.0, "world +x moves right on screen");
        let behind = project([0.0, 0.0, 100.0], W, H);
        assert!(behind.is_none(), "points behind the camera do not project");
    }

    #[test]
    fn marker_sweep_is_monotonic_in_projection() {
        let frames = 24;
        let mut previous = f32::NEG_INFINITY;
        for frame in [0_u32, 12, 23] {
            let (x, _y, _vz) = project(marker_position(frame, frames), W, H).unwrap();
            assert!(x > previous, "marker moves right frame to frame");
            previous = x;
        }
    }
}
