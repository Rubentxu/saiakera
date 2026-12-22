//! SAI-173: native quality-profile measurement driver for
//! the optional Bevy GPU 3D profile, beside the portable
//! CPU driver in `saiakera::quality_profile`.
//!
//! One headless Bevy session (SAI-072 lineage; the SAI-178
//! encode session is reused read-only and not altered)
//! renders the same declared workload both profiles
//! measure: the 256-instance radial gallery (SAI-167) of
//! one resident prototype under the shared spec camera at
//! 576x324, static pose. Per hot frame the phases are
//! timed separately — submit (`SubApps::update`), queue
//! wait (device poll), readback (copy + map + padded-row
//! strip) — then the shared encode phase feeds the stored
//! frames through the same discovered external ffmpeg the
//! portable driver uses. Framing reuses the SAI-178 pick
//! selection on the ID pass; temporal stability is the
//! hash of repeated identical poses. VRAM is the host-wide
//! `nvidia-smi` total-used delta sampled while the
//! session is alive (declared method), RAM the process
//! VmHWM peak; unavailable counters stay unknown.
//!
//! Modes (spike `profile`): `cpu` portable only, `bevy`
//! GPU 3D only, `both` (default) portable + Bevy + subject
//! parity + recommendation. There is no CPU-image or
//! software fallback: a software adapter is refused by
//! the core assessment before any frame renders, and a
//! forced absence exits 2 in `main` before any device
//! exists. Exit 0 only when the requested measurements
//! were produced on real hardware / the real portable
//! path; timings grant no publication authority.

use std::time::Instant;

use bevy::app::{AppLabel, SubApps};
use bevy::camera::{ImageRenderTarget, PerspectiveProjection, Projection, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{AmbientLight, DirectionalLight};
use bevy::mesh::{Indices, PrimitiveTopology};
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

use saiakera::headless_encode::{
    DeviceInfo, assess_hardware_device, padded_row_bytes, strip_padded_rows,
};
use saiakera::quality_profile::{
    CapacityLimits, FrameSample, FramingCheck, GeometryFacts, MemoryFacts, ParityCheck, PickFact,
    ProfileMeasurement, ProfileSpec, QualityProfile, StabilityCheck, build_gallery, id_centroid,
    measure_portable, peak_ram_kib, recommend, select_pick_candidates, spec_from_env, summarize,
    time_encode_phase, unsupported_cases,
};

use crate::{PROBE_SHADER, PROBE_WGSL, ProbeMaterial, decode24};

const PICK_ID_BASE: u32 = 1000;

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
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

/// One live measurement session: sub-apps, targets,
/// gallery entities over the shared handles and camera.
struct Session {
    apps: SubApps,
    rgb_target: Handle<Image>,
    id_target: Handle<Image>,
    camera: Entity,
    gallery_rgb: Vec<Entity>,
    gallery_id: Vec<Entity>,
    buffer: Option<bevy::render::render_resource::Buffer>,
    padded_row: usize,
    adapter: DeviceInfo,
}

struct ColdBreakdown {
    construct_ms: f64,
    allocate_ms: f64,
    first_update_ms: f64,
    total_ms: f64,
}

impl Session {
    fn init(
        spec: &ProfileSpec,
        gallery: &saiakera::procedural::gallery::Gallery,
    ) -> Result<(Self, ColdBreakdown), String> {
        let t_total = Instant::now();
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
        let t_alloc = Instant::now();

        let shader_handle = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Shader>>()
                .add(Shader::from_wgsl(PROBE_WGSL, "sai025_probe.wgsl"))
        };
        let _ = PROBE_SHADER.set(shader_handle);

        let mut make_target = |format: TextureFormat| {
            let mut image = Image::new_target_texture(spec.width, spec.height, format, None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
            apps.main
                .world_mut()
                .resource_mut::<Assets<Image>>()
                .add(image)
        };
        let rgb_target = make_target(TextureFormat::Rgba8UnormSrgb);
        let id_target = make_target(TextureFormat::Rgba8Unorm);

        let gallery_mesh = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(bevy_mesh_from_core(gallery.prototype()))
        };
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
        let mut gallery_rgb = Vec::with_capacity(gallery.instances().len());
        let mut gallery_id = Vec::with_capacity(gallery.instances().len());
        for (position, inst) in gallery.instances().iter().enumerate() {
            let local = bevy_transform_of(&inst.transform);
            gallery_rgb.push(
                world
                    .spawn((
                        Mesh3d(gallery_mesh.clone()),
                        MeshMaterial3d::<StandardMaterial>(rgb_material.clone()),
                        local,
                        Visibility::Visible,
                    ))
                    .id(),
            );
            gallery_id.push(
                world
                    .spawn((
                        Mesh3d(gallery_mesh.clone()),
                        MeshMaterial3d::<ProbeMaterial>(id_materials[position].clone()),
                        local,
                        Visibility::Hidden,
                    ))
                    .id(),
            );
        }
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
                    fov: spec.fov_deg.to_radians(),
                    aspect_ratio: spec.width as f32 / spec.height as f32,
                    near: 0.1,
                    far: 100.0,
                    ..default()
                }),
                Transform::from_translation(Vec3::from_array(spec.eye))
                    .looking_at(Vec3::from_array(spec.target), Vec3::Y),
                AmbientLight {
                    color: Color::WHITE,
                    brightness: 55.0,
                    affects_lightmapped_meshes: true,
                },
                Tonemapping::None,
                Msaa::Off,
            ))
            .id();
        let allocate_ms = ms(t_alloc.elapsed());

        let mut session = Session {
            apps,
            rgb_target,
            id_target,
            camera,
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
        let t_first = Instant::now();
        session.apps.update();
        let first_update_ms = ms(t_first.elapsed());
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
        assess_hardware_device(&session.adapter).map_err(|e| e.to_string())?;
        let padded_row = RenderDevice::align_copy_bytes_per_row(spec.width as usize * 4);
        debug_assert_eq!(padded_row, padded_row_bytes(spec.width));
        let buffer = {
            let device = session.apps.main.world().resource::<RenderDevice>();
            device.create_buffer(&bevy::render::render_resource::BufferDescriptor {
                label: Some("sai173-readback"),
                size: (padded_row * spec.height as usize) as u64,
                usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        session.buffer = Some(buffer);
        session.padded_row = padded_row;
        session.poll_wait();
        Ok((
            session,
            ColdBreakdown {
                construct_ms,
                allocate_ms,
                first_update_ms,
                total_ms: ms(t_total.elapsed()),
            },
        ))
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
        for entity in &self.gallery_rgb {
            *world
                .get_mut::<Visibility>(*entity)
                .expect("rgb visibility") = Visibility::Hidden;
        }
        for entity in &self.gallery_id {
            *world.get_mut::<Visibility>(*entity).expect("id visibility") = Visibility::Visible;
        }
    }

    /// Bounded readback of one target (copy on the render
    /// queue, map, strip padding through the core rule),
    /// timed as one readback phase including the map wait.
    fn readback_tight(
        &mut self,
        target: &Handle<Image>,
        spec: &ProfileSpec,
    ) -> Result<Vec<u8>, String> {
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
                    width: spec.width,
                    height: spec.height,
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
        rx.recv()
            .expect("map_async callback")
            .map_err(|e| e.to_string())?;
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
        let tight = strip_padded_rows(&mapped, spec.width, spec.height, padded_row)
            .map_err(|e| e.to_string())?;
        Ok(tight)
    }

    /// One timed RGB frame with phases split: submit,
    /// queue wait, readback.
    fn timed_rgb_frame(&mut self, spec: &ProfileSpec) -> Result<(FrameSample, Vec<u8>), String> {
        let t0 = Instant::now();
        self.apps.update();
        let render_ms = ms(t0.elapsed());
        let t1 = Instant::now();
        self.poll_wait();
        let queue_ms = ms(t1.elapsed());
        let t2 = Instant::now();
        let target = self.rgb_target.clone();
        let tight = self.readback_tight(&target, spec)?;
        let readback_ms = ms(t2.elapsed());
        Ok((
            FrameSample {
                render_ms,
                queue_ms: Some(queue_ms),
                readback_ms: Some(readback_ms),
                encode_ms: None,
            },
            tight,
        ))
    }

    fn render_id_frame(&mut self, spec: &ProfileSpec) -> Result<Vec<u8>, String> {
        self.apps.update();
        self.poll_wait();
        let target = self.id_target.clone();
        self.readback_tight(&target, spec)
    }
}

/// Host total GPU memory used in MiB via `nvidia-smi`
/// (declared method: host-wide total, not per-process
/// driver accounting). `None` when unavailable.
fn gpu_memory_used_mib() -> Option<f64> {
    let out = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Output of the Bevy measurement: the record plus the
/// raw decoded ID values and framing picks, for parity.
struct BevyRun {
    measurement: ProfileMeasurement,
    raw_ids: Vec<u32>,
    picks: Vec<PickFact>,
    draws_rgb_submitted: u64,
    draws_id_submitted: u64,
}

fn measure_bevy(spec: &ProfileSpec) -> Result<BevyRun, String> {
    let gallery = build_gallery(spec).map_err(|e| e.to_string())?;
    let camera = spec.resolved_camera().map_err(|e| e.to_string())?;
    let resident_triangles = gallery.prototype().triangles() as u32;
    let declared = CapacityLimits::declared_headless(spec, resident_triangles);
    let vram_baseline = gpu_memory_used_mib();
    let (mut session, cold) = Session::init(spec, &gallery)?;
    let adapter = session.adapter.clone();
    println!(
        "{{\"row\":\"adapter\",\"name\":\"{}\",\"driver\":\"{}\",\"device_type\":\"{}\",\"hardware_assessed\":true,\"bench\":\"bevy-gpu-3d\"}}",
        esc(&adapter.name),
        esc(&adapter.driver),
        esc(&adapter.device_type)
    );
    session.show_rgb();
    for _ in 0..spec.warmup {
        let _ = session.timed_rgb_frame(spec)?;
    }
    let vram_during = gpu_memory_used_mib();
    let mut samples: Vec<FrameSample> = Vec::new();
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut hashes: Vec<String> = Vec::new();
    for _ in 0..spec.samples {
        let (sample, tight) = session.timed_rgb_frame(spec)?;
        hashes.push(blake3::hash(&tight).to_hex().to_string());
        frames.push(tight);
        samples.push(sample);
    }
    session.show_id();
    let id_frame = session.render_id_frame(spec)?;
    let raw_ids: Vec<u32> = id_frame
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| decode24(px))
        .collect();
    // Framing on the ID pass (same selection rule as CPU).
    let candidates = select_pick_candidates(&gallery, &camera, spec.width, spec.height);
    let mut picks: Vec<PickFact> = Vec::new();
    let mut matched = 0_usize;
    let mut max_error: Option<f64> = None;
    for cand in &candidates {
        let (x, y) = (
            cand.projected.0.round() as usize,
            cand.projected.1.round() as usize,
        );
        let offset = (y * spec.width as usize + x) * 4;
        let sampled = decode24(&id_frame[offset..offset + 4]);
        let is_match = sampled >= PICK_ID_BASE && sampled - PICK_ID_BASE == cand.instance_index;
        if is_match {
            matched += 1;
            picks.push(PickFact {
                instance_index: cand.instance_index,
                instance_key: cand.instance_key.clone(),
                pixel: [x as u32, y as u32],
            });
        }
        if let Some((cx, cy, _)) =
            id_centroid(&raw_ids, spec.width, PICK_ID_BASE + cand.instance_index)
        {
            let err = ((cx - f64::from(cand.projected.0)).powi(2)
                + (cy - f64::from(cand.projected.1)).powi(2))
            .sqrt();
            max_error = Some(max_error.map_or(err, |m: f64| m.max(err)));
        }
    }
    let framing_passed = candidates.len() == 2
        && matched == 2
        && max_error.is_some_and(|e| e <= declared.framing_tolerance_px);
    let distinct = {
        let mut sorted = hashes.clone();
        sorted.sort();
        sorted.dedup();
        sorted.len()
    };
    let encode = time_encode_phase(spec, &frames).map_err(|e| e.to_string())?;
    for (sample, encode_ms) in samples.iter_mut().zip(encode.per_frame_ms.iter()) {
        sample.encode_ms = *encode_ms;
    }
    let mut unknown_counters: Vec<String> = vec![
        "hardware_draw_counters: draws counted at the submission seam (visible entities per pass), not from driver counters".to_string(),
    ];
    let mut not_run: Vec<String> = vec![
        "out-of-order GPU readback completions: NOT_RUN live (single queue FIFO; logic unit-proven in headless_encode)".to_string(),
        "cross-device transfer: NOT_RUN (bound to this device/run)".to_string(),
    ];
    if !encode.problems.is_empty() {
        unknown_counters.push("encode_ms: not measured (see not_run)".to_string());
        not_run.extend(encode.problems.iter().cloned());
    }
    let ram = peak_ram_kib();
    if ram.is_none() {
        unknown_counters.push("ram_peak: /proc/self/status unavailable on this host".to_string());
    }
    let (vram_used, vram_source) = match (vram_baseline, vram_during) {
        (Some(_), Some(during)) => (
            Some(during),
            "nvidia-smi host-wide total used MiB sampled while the session was alive (declared method; not per-process accounting)".to_string(),
        ),
        _ => {
            unknown_counters.push(
                "vram_used: no nvidia-smi reading available on this host/device".to_string(),
            );
            (None, "unavailable: nvidia-smi absent or failed (reported unknown)".to_string())
        }
    };
    let draws_rgb =
        (spec.samples as u64 + u64::from(spec.warmup)) * gallery.instances().len() as u64;
    let measurement = ProfileMeasurement {
        schema: saiakera::quality_profile::QUALITY_PROFILE_SCHEMA.to_string(),
        profile: QualityProfile::BevyGpu3d,
        capability: QualityProfile::BevyGpu3d.capability(),
        spec_digest: spec.digest(),
        width: spec.width,
        height: spec.height,
        backend: "bevy_gpu_3d_headless".to_string(),
        device: Some(adapter),
        hardware_assessed: true,
        fallback: "none: software adapter refused before rendering; no CPU-image fallback is taken".to_string(),
        settings: vec![
            format!("output={}x{} (declared spec frame)", spec.width, spec.height),
            "backend=bevy headless SubApps, synchronous_pipeline_compilation=true".to_string(),
            "shading=lit StandardMaterial PBR (shadows off, Tonemapping::None, Msaa::Off); NOT comparable to flat meshview RGB".to_string(),
            "residency=one shared mesh handle + one shared RGB material handle for all instances; instance transforms set once at spawn (static pose)".to_string(),
            "phases=render_ms is SubApps::update submit; queue_ms is device poll wait; readback_ms is copy+map+strip incl. map wait".to_string(),
            format!("pose=static, camera eye={:?} target={:?} fov={}deg", spec.eye, spec.target, spec.fov_deg),
            format!("encoder={} crf={} limited yuv420p via external ffmpeg", spec.encoder, spec.crf),
            format!("warmup={} discarded, samples={} timed", spec.warmup, spec.samples),
        ],
        geometry: GeometryFacts {
            instances: gallery.instances().len() as u32,
            resident_triangles,
            logical_triangles: u64::from(resident_triangles) * gallery.instances().len() as u64,
            resident_vertices: gallery.prototype().vertices.len() as u32,
        },
        cold_load_ms: Some(cold.total_ms),
        cold_breakdown: vec![
            ("construct_ms".to_string(), Some(cold.construct_ms)),
            ("allocate_targets_entities_ms".to_string(), Some(cold.allocate_ms)),
            ("first_update_ms_incl_upload_ms".to_string(), Some(cold.first_update_ms)),
        ],
        summary: summarize(&samples),
        encode_finish_ms: encode.finish_ms,
        encoder: encode.encoder,
        memory: MemoryFacts {
            ram_peak_kib: ram,
            ram_source: "/proc/self/status VmHWM (process peak; cumulative in both mode)".to_string(),
            vram_used_mib: vram_used,
            vram_baseline_mib: vram_baseline,
            vram_source,
        },
        framing: Some(FramingCheck {
            picks_checked: candidates.len(),
            picks_matched: matched,
            max_centre_error_px: max_error,
            tolerance_px: declared.framing_tolerance_px,
            passed: framing_passed,
        }),
        stability: Some(StabilityCheck {
            repeats: hashes.len(),
            distinct_hashes: distinct,
            stable: distinct == 1,
        }),
        unknown_counters,
        not_run,
        samples,
    };
    Ok(BevyRun {
        measurement,
        raw_ids,
        picks,
        draws_rgb_submitted: draws_rgb,
        draws_id_submitted: gallery.instances().len() as u64,
    })
}

/// Cross-profile subject parity over the two ID
/// observations (instance identity per pixel).
fn parity_check(
    cpu_ids: &[u32],
    instance_order: &[u32],
    bevy_raw: &[u32],
    cpu_picks: &[PickFact],
    width: u32,
    tolerance_ratio: f64,
) -> ParityCheck {
    let total = cpu_ids.len().min(bevy_raw.len());
    let mut agree = 0_usize;
    for i in 0..total {
        let cpu_inst: Option<u32> = if cpu_ids[i] == 0 {
            None
        } else {
            instance_order.get((cpu_ids[i] - 1) as usize).copied()
        };
        let raw = bevy_raw[i];
        let bevy_inst: Option<u32> = if raw == 0 {
            None
        } else if raw >= PICK_ID_BASE {
            Some(raw - PICK_ID_BASE)
        } else {
            Some(u32::MAX)
        };
        if cpu_inst == bevy_inst {
            agree += 1;
        }
    }
    let disagree = total - agree;
    let ratio = if total == 0 {
        1.0
    } else {
        disagree as f64 / total as f64
    };
    let mut picks_matched = 0_usize;
    for pick in cpu_picks {
        let offset = pick.pixel[1] as usize * width as usize + pick.pixel[0] as usize;
        if let Some(&raw) = bevy_raw.get(offset)
            && raw >= PICK_ID_BASE
            && raw - PICK_ID_BASE == pick.instance_index
        {
            picks_matched += 1;
        }
    }
    let passed =
        ratio <= tolerance_ratio && picks_matched == cpu_picks.len() && !cpu_picks.is_empty();
    ParityCheck {
        total_px: total,
        agree_px: agree,
        disagree_px: disagree,
        disagree_ratio: ratio,
        tolerance_ratio,
        picks_checked: cpu_picks.len(),
        picks_matched,
        passed,
    }
}

fn print_measurement_row(run_tag: &str, m: &ProfileMeasurement) {
    let body = serde_json::to_string(m).expect("measurement serializes");
    println!("{{\"row\":\"measurement\",\"run\":\"{run_tag}\",\"measurement\":{body}}}");
}

fn print_pick_rows(tag: &str, picks: &[PickFact]) {
    for p in picks {
        println!(
            "{{\"row\":\"pick\",\"profile\":\"{tag}\",\"instance_index\":{},\"instance_key\":\"{}\",\"pixel\":[{},{}],\"match\":true}}",
            p.instance_index,
            esc(&p.instance_key),
            p.pixel[0],
            p.pixel[1]
        );
    }
}

fn print_unsupported_rows() {
    for case in unsupported_cases() {
        let body = serde_json::to_string(&case).expect("case serializes");
        println!("{{\"row\":\"unsupported\",\"case\":{body}}}");
    }
}

/// Spike `profile` entry: `cpu`, `bevy` or `both`.
pub fn run_profile(sub: &str) -> i32 {
    let total_start = Instant::now();
    let spec = spec_from_env();
    if let Err(e) = spec.validate() {
        println!(
            "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
            e.code,
            esc(&e.message)
        );
        return 2;
    }
    println!(
        "{{\"row\":\"spec\",\"spec_digest\":\"{}\",\"width\":{},\"height\":{},\"instances\":{},\"seed\":{},\"radius_m\":{},\"warmup\":{},\"samples\":{},\"encoder\":\"{}\",\"crf\":{},\"mode\":\"profile-{}\"}}",
        spec.digest(),
        spec.width,
        spec.height,
        spec.instances,
        spec.seed,
        spec.radius_m,
        spec.warmup,
        spec.samples,
        esc(&spec.encoder),
        spec.crf,
        esc(sub)
    );
    let want_cpu = sub == "cpu" || sub == "both";
    let want_bevy = sub == "bevy" || sub == "both";
    if !want_cpu && !want_bevy {
        println!(
            "{{\"row\":\"limitation\",\"kind\":\"invalid_profile_mode\",\"status\":\"unsupported\",\"detail\":\"unknown profile sub-mode `{}` (expected cpu|bevy|both)\"}}",
            esc(sub)
        );
        return 2;
    }
    let mut portable_run = None;
    if want_cpu {
        match measure_portable(&spec) {
            Ok(mut run) => {
                if want_bevy {
                    // The portable-only NOT_RUN note does not
                    // belong to a combined run; the Bevy side
                    // is measured below under the same spec.
                    run.measurement
                        .not_run
                        .retain(|s| !s.contains("portable-only run"));
                }
                print_measurement_row("portable-cpu", &run.measurement);
                print_pick_rows("portable-cpu", &run.picks);
                portable_run = Some(run);
            }
            Err(e) => {
                println!(
                    "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                    e.code,
                    esc(&e.message)
                );
                return 2;
            }
        }
    }
    let mut bevy_run = None;
    if want_bevy {
        match measure_bevy(&spec) {
            Ok(run) => {
                print_measurement_row("bevy-gpu-3d", &run.measurement);
                print_pick_rows("bevy-gpu-3d", &run.picks);
                println!(
                    "{{\"row\":\"counters\",\"profile\":\"bevy-gpu-3d\",\"draws_rgb_submitted\":{},\"draws_id_submitted\":{},\"note\":\"submission-seam counts (visible entities per pass), not driver counters\"}}",
                    run.draws_rgb_submitted, run.draws_id_submitted
                );
                bevy_run = Some(run);
            }
            Err(e) => {
                let kind = if e.contains("software rasterizer") || e.contains("empty") {
                    "software_fallback_rejected"
                } else {
                    "device_unavailable"
                };
                println!(
                    "{{\"row\":\"limitation\",\"kind\":\"{kind}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
                    esc(&e)
                );
                print_unsupported_rows();
                println!(
                    "{{\"row\":\"summary\",\"mode\":\"profile-{sub}\",\"status\":\"not_run\",\"duration_ms\":{:.1}}}",
                    ms(total_start.elapsed())
                );
                return 2;
            }
        }
    }
    let mut parity: Option<ParityCheck> = None;
    if let (Some(cpu), Some(bevy)) = (&portable_run, &bevy_run) {
        let limits =
            CapacityLimits::declared_headless(&spec, bevy.measurement.geometry.resident_triangles);
        let check = parity_check(
            &cpu.frame_ids,
            &cpu.instance_order,
            &bevy.raw_ids,
            &cpu.picks,
            spec.width,
            limits.parity_tolerance_ratio,
        );
        let body = serde_json::to_string(&check).expect("parity serializes");
        println!("{{\"row\":\"parity\",\"parity\":{body}}}");
        parity = Some(check);
    }
    if sub == "both" {
        let limits = CapacityLimits::declared_headless(
            &spec,
            portable_run
                .as_ref()
                .map(|r| r.measurement.geometry.resident_triangles)
                .unwrap_or(0),
        );
        let mut measurements: Vec<ProfileMeasurement> = Vec::new();
        if let Some(cpu) = &portable_run {
            measurements.push(cpu.measurement.clone());
        }
        if let Some(bevy) = &bevy_run {
            measurements.push(bevy.measurement.clone());
        }
        let rec = recommend(&measurements, parity.as_ref(), &limits);
        let body = serde_json::to_string(&rec).expect("recommendation serializes");
        println!("{{\"row\":\"recommendation\",\"recommendation\":{body}}}");
    }
    print_unsupported_rows();
    let status = if want_bevy && bevy_run.is_none() {
        "not_run"
    } else {
        "pass"
    };
    println!(
        "{{\"row\":\"summary\",\"mode\":\"profile-{sub}\",\"status\":\"{status}\",\"duration_ms\":{:.1}}}",
        ms(total_start.elapsed())
    );
    if status == "pass" { 0 } else { 2 }
}
