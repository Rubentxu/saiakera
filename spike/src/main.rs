//! SAI-024 spike: does Bevy headless (no window) on wgpu preserve the CPU
//! Puerto verdict? Renders the Puerto primitives (drone sphere + opaque pier)
//! from the CPU camera poses at 500/550 cm for frames 71-73, reads the GPU
//! image back, and counts drone-visible pixels by unlit colour ID (red =
//! drone, blue = pier, black = background).
//!
//! Pose math mirrors `src/scene.rs` View::build / Layout::puerto of the
//! saiakera crate at base 64e976b (copied values, crate not modified):
//! W=576 H=324, vertical half-FOV 19 deg, smoothstep dolly, drone bob
//! 0.12*sin(seconds*2.7) with seconds = frame/24.
//!
//! Usage: sai024-bevy-spike [sequential|isolated-f72|reordered]
//! Output: one JSON object per line (adapter/startup row, then per-frame rows).

use std::sync::mpsc;
use std::time::Instant;

use bevy::app::{AppLabel, SubApps};
use bevy::camera::{ImageRenderTarget, Projection, PerspectiveProjection, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::mesh::{MeshBuilder, SphereKind, SphereMeshBuilder};
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode, PollType, TexelCopyBufferInfo,
    TexelCopyBufferLayout, TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice, RenderQueue};
use bevy::render::texture::GpuImage;
use bevy::render::{RenderApp, RenderPlugin};
use bevy::window::ExitCondition;

const W: u32 = 576;
const H: u32 = 324;
const FRAMES: f32 = 120.0;
const FPS: f32 = 24.0;
const RADIUS: f32 = 1.21;
const PIER_LO: Vec3 = Vec3::new(-0.99, -0.1, 2.50);
const PIER_HI: Vec3 = Vec3::new(0.99, 6.4, 3.35);
const DRONE_REST: Vec3 = Vec3::new(0.0, 2.34, -2.0);
const TARGET: Vec3 = Vec3::new(0.0, 2.32, -2.0);

/// CPU pose for (frame, end_cm), mirror of View::build in scene.rs.
fn pose(frame: u16, end_cm: u16) -> (Vec3, Vec3) {
    let u = frame as f32 / (FRAMES - 1.0);
    let x = end_cm as f32 * 0.01 * u * u * (3.0 - 2.0 * u);
    let eye = Vec3::new(x, 2.0 + 0.55 * u, 8.0);
    let seconds = frame as f32 / FPS;
    let drone = DRONE_REST + Vec3::new(0.0, 0.12 * (seconds * 2.7).sin(), 0.0);
    (eye, drone)
}

#[derive(Default, Clone, Copy)]
struct Counts {
    red: u32,
    blue: u32,
    black: u32,
    other: u32,
}

fn classify(rgba: &[u8]) -> Counts {
    let mut c = Counts::default();
    for px in rgba.chunks_exact(4) {
        let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
        if r < 16 && g < 16 && b < 16 {
            c.black += 1;
        } else if r >= 150 && r > g + 50 && r > b + 50 {
            c.red += 1;
        } else if b >= 120 && b > r + 50 && b > g + 50 {
            c.blue += 1;
        } else {
            c.other += 1;
        }
    }
    c
}

#[derive(Clone, Copy)]
struct Times {
    submit_ms: f64,
    gpu_wait_ms: f64,
    read_ms: f64,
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
            );
        app.finish();
        app.cleanup();
        let mut apps = std::mem::take(app.sub_apps_mut());
        let construct_ms = ms(t0.elapsed());

        // Render target image 576x324, copyable back to CPU.
        let mut target_image = Image::new_target_texture(
            W,
            H,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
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
                sectors: 160,
                stacks: 120,
            },
        )
        .build();
        let pier_size = PIER_HI - PIER_LO;
        let pier_center = (PIER_HI + PIER_LO) * 0.5;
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
                .add(Cuboid::new(pier_size.x, pier_size.y, pier_size.z))
        };
        let red = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color: Color::srgb(1.0, 0.0, 0.0),
                    unlit: true,
                    reflectance: 0.0,
                    ..default()
                })
        };
        let blue = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color: Color::srgb(0.0, 0.0, 1.0),
                    unlit: true,
                    reflectance: 0.0,
                    ..default()
                })
        };

        let world = apps.main.world_mut();
        let drone = world
            .spawn((
                Mesh3d(sphere_handle),
                MeshMaterial3d(red),
                Transform::from_translation(DRONE_REST),
                Visibility::Visible,
            ))
            .id();
        let pier = world
            .spawn((
                Mesh3d(pier_handle),
                MeshMaterial3d(blue),
                Transform::from_translation(pier_center),
                Visibility::Visible,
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
                label: Some("sai024-readback"),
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

    fn set_pose(&mut self, frame: u16, end_cm: u16, pier_visible: bool) {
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
        let (tx, rx) = mpsc::channel();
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

    /// One measured render: pose, submit (CPU update), GPU completion wait,
    /// then copy-out + map readback. Times kept separate per AC2.
    fn render(&mut self, frame: u16, end_cm: u16, pier_visible: bool) -> (Counts, Times) {
        self.set_pose(frame, end_cm, pier_visible);
        let t0 = Instant::now();
        self.apps.update();
        let submit_ms = ms(t0.elapsed());
        let t1 = Instant::now();
        self.poll_wait();
        let gpu_wait_ms = ms(t1.elapsed());
        let t2 = Instant::now();
        let data = self.readback();
        let read_ms = ms(t2.elapsed());
        (classify(&data), Times {
            submit_ms,
            gpu_wait_ms,
            read_ms,
        })
    }
}

fn main() {
    let mode = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sequential".to_string());
    let sequence: Vec<(u16, u16)> = match mode.as_str() {
        "isolated-f72" => vec![(72, 500), (72, 550)],
        "reordered" => vec![(73, 500), (71, 500), (72, 500), (73, 550), (72, 550), (71, 550)],
        _ => vec![(71, 500), (72, 500), (73, 500), (71, 550), (72, 550), (73, 550)],
    };
    let (mut spike, construct_ms) = Spike::new();
    let first_ms = spike.init_device();
    let t_pre = Instant::now();
    for _ in 0..3 {
        spike.render(72, 500, true);
    }
    let preroll_ms = ms(t_pre.elapsed());
    println!(
        "{{\"row\":\"startup\",\"mode\":\"{}\",\"construct_ms\":{:.3},\"first_update_ms\":{:.3},\"preroll3_ms\":{:.3},\"arranque_ms\":{:.3},\"adapter\":{}}}",
        mode,
        construct_ms,
        first_ms,
        preroll_ms,
        construct_ms + first_ms + preroll_ms,
        spike.adapter_json()
    );
    for (frame, end_cm) in sequence {
        let (iso, t_iso) = spike.render(frame, end_cm, false);
        let (vis, t_vis) = spike.render(frame, end_cm, true);
        println!(
            "{{\"row\":\"pair\",\"mode\":\"{}\",\"end_cm\":{},\"frame\":{},\"iso_red\":{},\"iso_blue\":{},\"iso_black\":{},\"iso_other\":{},\"vis_red\":{},\"vis_blue\":{},\"vis_black\":{},\"vis_other\":{},\"iso_submit_ms\":{:.3},\"iso_gpu_wait_ms\":{:.3},\"iso_read_ms\":{:.3},\"vis_submit_ms\":{:.3},\"vis_gpu_wait_ms\":{:.3},\"vis_read_ms\":{:.3}}}",
            mode,
            end_cm,
            frame,
            iso.red,
            iso.blue,
            iso.black,
            iso.other,
            vis.red,
            vis.blue,
            vis.black,
            vis.other,
            t_iso.submit_ms,
            t_iso.gpu_wait_ms,
            t_iso.read_ms,
            t_vis.submit_ms,
            t_vis.gpu_wait_ms,
            t_vis.read_ms
        );
    }
}
