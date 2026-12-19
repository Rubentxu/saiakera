//! Generic SAI-072 adapter renderer: the promoted form of the
//! SAI-024/025 headless probe.
//!
//! Where the Puerto modes in `main.rs` keep their proven
//! hard-coded entities (subject sphere, pier, pier2) and pose
//! math, this module renders an arbitrary [`AdapterItem`] set
//! through the same seams the spike established: no winit
//! feature, `SubApps` pumped by hand, synchronous pipeline
//! compilation, `Msaa::Off`, `Tonemapping::None`, bounded
//! texture-to-buffer readback on the render queue.
//!
//! Passes over one item set, in declaration order:
//!
//! 1. RGB pass — each item on its own `bevy_pbr`
//!    `StandardMaterial` (untextured `base_color`, roughness
//!    0.85, metallic 0), lit by a directional light with
//!    shadow maps enabled plus a camera ambient light, into an
//!    `Rgba8UnormSrgb` target. Rendered twice (shadows on,
//!    shadows off) so the evidence row can report the shadow
//!    pixel difference instead of asserting it.
//! 2. Integer ID pass — the SAI-025 `ProbeMaterial` (`kind=0`)
//!    per item, exact u24le bytes, ID 0 background.
//! 3. Linear depth pass — the same material with `kind=1`
//!    (euclidean camera distance in millimetres, u24le).
//!
//! World affines are baked into the uploaded vertices (see
//! [`crate::contract`]), so the entities sit at the identity
//! transform and only visibility/material/target swaps select
//! the pass. Two entity sets exist per item — one typed for
//! `ProbeMaterial`, one for `StandardMaterial` — because Bevy
//! material components are typed and cannot be swapped across
//! material types at runtime; handles swap within a type.
//!
//! Failure is explicit: contract violations print an
//! `AdapterError` row and exit 2 before any device is created,
//! and a device-creation panic is caught by the caller in
//! `main` and reported as `device_unavailable`. There is no
//! CPU-image fallback anywhere in this module.

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use bevy::app::{AppLabel, SubApps};
use bevy::camera::{ImageRenderTarget, PerspectiveProjection, Projection, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{AmbientLight, DirectionalLight};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::{MaterialPlugin, StandardMaterial};
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode, PollType, TexelCopyBufferInfo,
    TexelCopyBufferLayout, TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice, RenderQueue};
use bevy::render::texture::GpuImage;
use bevy::render::{RenderApp, RenderPlugin};
use bevy::shader::Shader;
use bevy::window::ExitCondition;

use saiakera::geometry::{Budget, ShapeDescriptor, meshgen};
use saiakera::modules::transforms::{Affine3, LocalTransform};
use saiakera::modules::{Assembly, Camera as ModuleCamera, CameraMode, Form, Instance, Road};
use saiakera::scene::Meter;

use crate::contract::{
    AdapterError, AdapterItem, AffineSpec, BACKGROUND_ID, BakedMesh, bake, validate_items,
};
use crate::{H, PROBE_SHADER, PROBE_WGSL, ProbeMaterial, Times, W, decode24};

/// Puerto pose constants reused by the parity sub-scene: the
/// subject/pier/camera arrangement is exactly F72 at end 500 cm
/// of `examples/puerto.json`, so the CPU oracle
/// (`planner::measure_view` over `scene::View`) measures the
/// same silhouette the GPU ID pass counts.
const FRAME: u32 = 72;
const FRAMES: u16 = 120;
const FPS: u16 = 24;
const END_CM: u16 = 500;
const CAMERA_TARGET: [f32; 3] = [0.0, 2.32, -2.0];

/// Actor IDs of the smoke scene. 1/2 keep the SAI-025 meaning
/// (subject/pier) so parity rows read the same as Puerto rows.
const SUBJECT_ID: u32 = 1;
const PIER_ID: u32 = 2;

/// The built smoke scene: contract items plus the CPU oracle
/// numbers for the aligned subject/pier sub-scene.
pub(crate) struct BuiltScene {
    pub(crate) items: Vec<AdapterItem>,
    pub(crate) eye: [f32; 3],
    pub(crate) fov_deg: f32,
    pub(crate) cpu_iso_px: u32,
    pub(crate) cpu_vis_px: u32,
    pub(crate) cpu_occ_depth_cm: Option<u32>,
}

fn generate(descriptor: &ShapeDescriptor) -> saiakera::geometry::Mesh {
    meshgen::generate(descriptor, &Budget::default()).expect("smoke descriptors are in budget")
}

fn instance(
    id: &str,
    form: Form,
    size: Option<[f32; 3]>,
    radius: Option<f32>,
    position: [f32; 3],
    actor: Option<&str>,
) -> Instance {
    Instance {
        id: id.to_string(),
        form,
        size,
        radius,
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: actor.map(str::to_string),
        part: None,
        representation: None,
    }
}

/// Builds the bounded smoke scene. Subject and pier poses come
/// from the SAI-070 resolver (`resolve_at` over an assembly at
/// the explicit frame); ground likewise. Capsule and cylinder
/// poses compose `LocalTransform` affines directly (rotation,
/// non-uniform scale and a non-zero pivot), cone and ellipsoid
/// from plain local transforms. Every mesh is generated by
/// SAI-069 `meshgen` from its descriptor — nothing is copied
/// from the Puerto spike's Bevy primitives.
pub(crate) fn build_scene() -> Result<BuiltScene, AdapterError> {
    let view = saiakera::scene::View::new(FRAME as u16, FRAMES, FPS, END_CM);
    let eye = view.eye.to_array();
    let drone = view.drone.to_array();
    let measurement = saiakera::planner::measure_view(&view, FRAME as u16);

    let assembly = Assembly {
        version: 1,
        name: "sai072-procedural".to_string(),
        road: Road {
            x_limits: [-8.0, 8.0],
            z_limits: [-8.0, 8.0],
        },
        camera: ModuleCamera {
            eye,
            eye_end: None,
            target: CAMERA_TARGET,
            target_actor: None,
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Fixed,
        },
        subject: "drone".to_string(),
        instances: vec![
            instance(
                "drone",
                Form::Sphere,
                None,
                Some(1.21),
                drone,
                Some("subject"),
            ),
            instance(
                "pier",
                Form::Box,
                Some([1.98, 6.5, 0.85]),
                None,
                [0.0, 3.15, 2.925],
                Some("pier"),
            ),
            instance(
                "ground",
                Form::Box,
                Some([16.0, 0.1, 12.0]),
                None,
                [0.0, -0.05, 0.5],
                Some("ground"),
            ),
        ],
    };
    let resolved = saiakera::modules::resolve_at(&assembly, FRAME);
    let affine_of = |id: &str| -> AffineSpec {
        let found = resolved
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("resolved instance {id}"));
        AffineSpec::from_core(&found.world_affine())
    };

    // Capsule tilted 65 degrees about Z from a local transform.
    let capsule_local = LocalTransform {
        rotation: Some([
            0.0,
            0.0,
            (65.0_f32.to_radians() * 0.5).sin(),
            (65.0_f32.to_radians() * 0.5).cos(),
        ]),
        scale: None,
        pivot: None,
    };
    let capsule_affine: Affine3 = capsule_local.affine(glam::Vec3::new(-1.8, 1.35, 1.8));

    // Cylinder: 25 degrees about X, non-uniform x scale 1.25 and
    // a pivot offset, composing through LocalTransform::affine.
    let cylinder_local = LocalTransform {
        rotation: Some([
            (25.0_f32.to_radians() * 0.5).sin(),
            0.0,
            0.0,
            (25.0_f32.to_radians() * 0.5).cos(),
        ]),
        scale: Some([1.25, 1.0, 1.0]),
        pivot: Some([Meter(0.2), Meter(0.0), Meter(0.0)]),
    };
    let cylinder_affine: Affine3 = cylinder_local.affine(glam::Vec3::new(2.4, 1.1, 0.6));

    let cone_local = LocalTransform {
        rotation: Some([
            0.0,
            0.0,
            (-20.0_f32.to_radians() * 0.5).sin(),
            (-20.0_f32.to_radians() * 0.5).cos(),
        ]),
        scale: None,
        pivot: None,
    };
    let cone_affine: Affine3 = cone_local.affine(glam::Vec3::new(-2.9, 0.95, 2.0));

    let ellipsoid_local = LocalTransform {
        rotation: Some([
            0.0,
            (40.0_f32.to_radians() * 0.5).sin(),
            0.0,
            (40.0_f32.to_radians() * 0.5).cos(),
        ]),
        scale: None,
        pivot: None,
    };
    let ellipsoid_affine: Affine3 = ellipsoid_local.affine(glam::Vec3::new(2.9, 1.9, 1.6));

    let items = vec![
        AdapterItem {
            actor_id: SUBJECT_ID,
            name: "subject".to_string(),
            mesh: generate(&ShapeDescriptor::Sphere {
                radius: Meter(1.21),
                segments: 160,
                rings: 120,
            }),
            world: affine_of("drone"),
            base_color_srgb: [1.0, 0.15, 0.1, 1.0],
            transparent: false,
        },
        AdapterItem {
            actor_id: PIER_ID,
            name: "pier".to_string(),
            mesh: generate(&ShapeDescriptor::Box {
                size: [Meter(1.98), Meter(6.5), Meter(0.85)],
            }),
            world: affine_of("pier"),
            base_color_srgb: [0.15, 0.3, 1.0, 1.0],
            transparent: false,
        },
        AdapterItem {
            actor_id: 3,
            name: "capsule".to_string(),
            mesh: generate(&ShapeDescriptor::Capsule {
                radius: Meter(0.35),
                length: Meter(1.1),
                segments: 32,
                hemisphere_rings: 12,
            }),
            world: AffineSpec::from_core(&capsule_affine),
            base_color_srgb: [0.1, 0.9, 0.35, 1.0],
            transparent: false,
        },
        AdapterItem {
            actor_id: 4,
            name: "cylinder".to_string(),
            mesh: generate(&ShapeDescriptor::Cylinder {
                radius: Meter(0.4),
                height: Meter(1.8),
                segments: 32,
            }),
            world: AffineSpec::from_core(&cylinder_affine),
            base_color_srgb: [1.0, 0.6, 0.1, 1.0],
            transparent: false,
        },
        AdapterItem {
            actor_id: 5,
            name: "ground".to_string(),
            mesh: generate(&ShapeDescriptor::Box {
                size: [Meter(16.0), Meter(0.1), Meter(12.0)],
            }),
            world: affine_of("ground"),
            base_color_srgb: [0.45, 0.45, 0.5, 1.0],
            transparent: false,
        },
        AdapterItem {
            actor_id: 6,
            name: "cone".to_string(),
            mesh: generate(&ShapeDescriptor::Cone {
                radius: Meter(0.45),
                height: Meter(1.3),
                segments: 24,
            }),
            world: AffineSpec::from_core(&cone_affine),
            base_color_srgb: [0.95, 0.85, 0.15, 1.0],
            transparent: false,
        },
        AdapterItem {
            actor_id: 7,
            name: "ellipsoid".to_string(),
            mesh: generate(&ShapeDescriptor::Ellipsoid {
                radii: [Meter(0.55), Meter(0.35), Meter(0.8)],
                segments: 32,
                rings: 24,
            }),
            world: AffineSpec::from_core(&ellipsoid_affine),
            base_color_srgb: [0.8, 0.2, 0.9, 1.0],
            transparent: false,
        },
    ];
    validate_items(&items)?;

    Ok(BuiltScene {
        items,
        eye,
        fov_deg: 38.0,
        cpu_iso_px: measurement.isolated_px,
        cpu_vis_px: measurement.visible_px,
        cpu_occ_depth_cm: measurement.occlusion.map(|o| o.depth_cm),
    })
}

/// One rendered item: the two typed entity sets share the same
/// baked mesh handle; only the material component type differs.
struct ItemRender {
    actor_id: u32,
    name: String,
    id_entity: Entity,
    rgb_entity: Entity,
    id_material: Handle<ProbeMaterial>,
    rgb_material: Handle<StandardMaterial>,
}

fn bevy_mesh(baked: &BakedMesh) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, baked.positions.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, baked.normals.clone())
    .with_inserted_indices(Indices::U32(baked.indices.clone()))
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

struct ProceduralSpike {
    apps: SubApps,
    id_target: Handle<Image>,
    rgb_target: Handle<Image>,
    camera: Entity,
    light: Entity,
    renders: Vec<ItemRender>,
    depth_material: Handle<ProbeMaterial>,
    buffer: Option<bevy::render::render_resource::Buffer>,
    padded_row: usize,
    /// SAI-078 appearance-only wave surface entity. It is
    /// never an `AdapterItem`, is hidden in ID/depth passes
    /// and carries no measurement meaning.
    water_entity: Entity,
    water_material: Handle<StandardMaterial>,
    water_visible: bool,
}

impl ProceduralSpike {
    fn new(scene: &BuiltScene) -> (Self, f64) {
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
            // StandardMaterial needs no explicit plugin here:
            // DefaultPlugins registers MaterialPlugin::<
            // StandardMaterial> in Bevy 0.19 (adding it again
            // panics with "plugin was already added", observed
            // in the first SAI-072 smoke attempt).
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
            let mut image = Image::new_target_texture(W, H, format, None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
            apps.main
                .world_mut()
                .resource_mut::<Assets<Image>>()
                .add(image)
        };
        let id_target = make_target(TextureFormat::Rgba8Unorm);
        let rgb_target = make_target(TextureFormat::Rgba8UnormSrgb);

        let depth_material = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<ProbeMaterial>>()
                .add(ProbeMaterial { id: 0, kind: 1 })
        };

        let mut renders: Vec<ItemRender> = Vec::with_capacity(scene.items.len());
        for item in &scene.items {
            let baked = bake(item).expect("scene items validated before construction");
            let mesh_handle = {
                apps.main
                    .world_mut()
                    .resource_mut::<Assets<Mesh>>()
                    .add(bevy_mesh(&baked))
            };
            let id_material = {
                apps.main
                    .world_mut()
                    .resource_mut::<Assets<ProbeMaterial>>()
                    .add(ProbeMaterial {
                        id: item.actor_id,
                        kind: 0,
                    })
            };
            let rgb_material = {
                apps.main
                    .world_mut()
                    .resource_mut::<Assets<StandardMaterial>>()
                    .add(StandardMaterial {
                        base_color: Color::Srgba(Srgba {
                            red: item.base_color_srgb[0],
                            green: item.base_color_srgb[1],
                            blue: item.base_color_srgb[2],
                            alpha: item.base_color_srgb[3],
                        }),
                        perceptual_roughness: 0.85,
                        metallic: 0.0,
                        ..default()
                    })
            };
            let world = apps.main.world_mut();
            let id_entity = world
                .spawn((
                    Mesh3d(mesh_handle.clone()),
                    MeshMaterial3d::<ProbeMaterial>(id_material.clone()),
                    Transform::IDENTITY,
                    Visibility::Hidden,
                ))
                .id();
            let rgb_entity = world
                .spawn((
                    Mesh3d(mesh_handle),
                    MeshMaterial3d::<StandardMaterial>(rgb_material.clone()),
                    Transform::IDENTITY,
                    Visibility::Hidden,
                ))
                .id();
            renders.push(ItemRender {
                actor_id: item.actor_id,
                name: item.name.clone(),
                id_entity,
                rgb_entity,
                id_material,
                rgb_material,
            });
        }

        // Appearance-only wave surface (SAI-078): spawned
        // hidden with a flat grid; `apply_look` swaps its
        // mesh/material and visibility per resolved look.
        let water_material = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial::default())
        };
        let flat_waves = crate::look::Waves {
            enabled: false,
            amplitude_m: 0.0,
            wavelength_m: 2.5,
            speed_mps: 0.8,
            level_m: 0.03,
        };
        let (w_pos, w_nor, w_idx) =
            crate::look::water_grid(&flat_waves, 0, 0.0, [0.0, 0.03, 0.5], [16.0, 12.0]);
        let water_mesh = {
            apps.main
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(bevy_mesh(&crate::contract::BakedMesh {
                    positions: w_pos,
                    normals: w_nor,
                    indices: w_idx,
                }))
        };
        let water_entity = apps
            .main
            .world_mut()
            .spawn((
                Mesh3d(water_mesh),
                MeshMaterial3d::<StandardMaterial>(water_material.clone()),
                Transform::IDENTITY,
                Visibility::Hidden,
            ))
            .id();

        let world = apps.main.world_mut();
        let light = world
            .spawn((
                DirectionalLight {
                    shadow_maps_enabled: true,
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
                    fov: scene.fov_deg.to_radians(),
                    aspect_ratio: W as f32 / H as f32,
                    near: 0.1,
                    far: 100.0,
                    ..default()
                }),
                Transform::from_translation(Vec3::from_array(scene.eye))
                    .looking_at(Vec3::from_array(CAMERA_TARGET), Vec3::Y),
                AmbientLight {
                    color: Color::WHITE,
                    brightness: 40.0,
                    affects_lightmapped_meshes: true,
                },
                Tonemapping::None,
                Msaa::Off,
            ))
            .id();
        (
            ProceduralSpike {
                apps,
                id_target,
                rgb_target,
                camera,
                light,
                renders,
                depth_material,
                buffer: None,
                padded_row: 0,
                water_entity,
                water_material,
                water_visible: false,
            },
            construct_ms,
        )
    }

    /// One bare update so the render device exists, then the
    /// bounded readback buffer (same sizing rule as SAI-025).
    fn init_device(&mut self) -> f64 {
        let t0 = Instant::now();
        self.apps.update();
        let first_ms = ms(t0.elapsed());
        let padded_row = RenderDevice::align_copy_bytes_per_row(W as usize * 4);
        let buffer = {
            let device = self.apps.main.world().resource::<RenderDevice>();
            device.create_buffer(&bevy::render::render_resource::BufferDescriptor {
                label: Some("sai072-readback"),
                size: (padded_row * H as usize) as u64,
                usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        self.buffer = Some(buffer);
        self.padded_row = padded_row;
        self.poll_wait();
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

    fn set_shadows(&mut self, enabled: bool) {
        let world = self.apps.main.world_mut();
        world
            .get_mut::<DirectionalLight>(self.light)
            .expect("directional light")
            .shadow_maps_enabled = enabled;
    }

    /// Applies one resolved SAI-078 look: per-item
    /// `StandardMaterial` parameters, key-light color/
    /// illuminance/shadows/transform (sweep evaluated at the
    /// look's explicit seed/time), camera ambient light,
    /// exponential fog and the appearance-only wave surface.
    /// Measurement entities, meshes and the ID/depth passes
    /// are not touched: only RGB material/light components
    /// change, so silhouette evidence cannot move.
    fn apply_look(
        &mut self,
        look: &crate::look::ResolvedLook,
        water_preset: &crate::look::MaterialPreset,
    ) {
        use bevy::color::{Color as BevyColor, LinearRgba, Srgba};
        use bevy::pbr::{DistanceFog, FogFalloff};
        let srgb4 = |c: [f32; 4]| {
            BevyColor::Srgba(Srgba {
                red: c[0],
                green: c[1],
                blue: c[2],
                alpha: c[3],
            })
        };
        let srgb3 = |c: [f32; 3]| srgb4([c[0], c[1], c[2], 1.0]);
        let apply_material = |material: &mut StandardMaterial,
                              preset: &crate::look::MaterialPreset| {
            material.base_color = srgb4(preset.base_color_srgb);
            material.perceptual_roughness = preset.roughness;
            material.metallic = preset.metallic;
            let lin = srgb3(preset.emissive_srgb).to_linear();
            let k = preset.emissive_intensity;
            material.emissive = LinearRgba {
                red: lin.red * k,
                green: lin.green * k,
                blue: lin.blue * k,
                alpha: 1.0,
            };
            material.emissive_exposure_weight = 1.0;
            material.fog_enabled = true;
            // Textures/shaders stay absent by construction:
            // the catalog has no field for them (rejected).
            material.base_color_texture = None;
            material.emissive_texture = None;
        };

        // Per-item materials (handles cloned first so the
        // render list borrow ends before the asset borrow).
        let handles: Vec<(String, Handle<StandardMaterial>)> = self
            .renders
            .iter()
            .map(|r| (r.name.clone(), r.rgb_material.clone()))
            .collect();
        {
            let mut assets = self
                .apps
                .main
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>();
            for (name, handle) in &handles {
                let preset = look
                    .materials
                    .get(name)
                    .unwrap_or_else(|| panic!("resolved look carries item {name}"));
                let mut material = assets
                    .get_mut(handle)
                    .unwrap_or_else(|| panic!("rgb material of {name}"));
                apply_material(&mut material, preset);
            }
            let mut water = assets
                .get_mut(&self.water_material)
                .expect("water material");
            apply_material(&mut water, water_preset);
        }

        let lighting = &look.lighting;
        let direction = crate::look::key_light_direction(lighting, look.seed, look.time_s);
        let target = Vec3::new(0.0, 1.0, 0.0);
        let world = self.apps.main.world_mut();
        {
            let mut light = world
                .get_mut::<DirectionalLight>(self.light)
                .expect("key light");
            light.color = srgb3(lighting.key_light.color_srgb);
            light.illuminance = lighting.key_light.illuminance_lux;
            light.shadow_maps_enabled = lighting.key_light.shadows;
            let mut transform = world
                .get_mut::<Transform>(self.light)
                .expect("light transform");
            *transform = Transform::from_translation(target + Vec3::from_array(direction) * 40.0)
                .looking_at(target, Vec3::Y);
        }
        {
            let mut ambient = world
                .get_mut::<AmbientLight>(self.camera)
                .expect("ambient light");
            ambient.color = srgb3(lighting.ambient.color_srgb);
            ambient.brightness = lighting.ambient.brightness;
        }
        if lighting.fog.density_per_m > 0.0 {
            world.entity_mut(self.camera).insert(DistanceFog {
                color: srgb3(lighting.fog.color_srgb),
                directional_light_color: BevyColor::NONE,
                directional_light_exponent: 1.0,
                falloff: FogFalloff::Exponential {
                    density: lighting.fog.density_per_m,
                },
            });
        } else {
            world.entity_mut(self.camera).remove::<DistanceFog>();
        }

        // Wave surface: rebuilt at the look instant when the
        // profile enables waves; hidden otherwise.
        self.water_visible = lighting.waves.enabled;
        if self.water_visible {
            let waves = &lighting.waves;
            let center = [0.0, waves.level_m, 0.5];
            let (positions, normals, indices) =
                crate::look::water_grid(waves, look.seed, look.time_s, center, [16.0, 12.0]);
            let mesh_handle = {
                let world = self.apps.main.world_mut();
                world
                    .resource_mut::<Assets<Mesh>>()
                    .add(bevy_mesh(&crate::contract::BakedMesh {
                        positions,
                        normals,
                        indices,
                    }))
            };
            let world = self.apps.main.world_mut();
            *world
                .get_mut::<Mesh3d>(self.water_entity)
                .expect("water mesh") = Mesh3d(mesh_handle);
        }
    }

    /// RGB pass configuration: RGB entities visible, ID entities
    /// hidden, sRGB target.
    fn show_rgb(&mut self) {
        self.set_target(&self.rgb_target.clone());
        let world = self.apps.main.world_mut();
        *world
            .get_mut::<Visibility>(self.water_entity)
            .expect("water visibility") = if self.water_visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        for item in &self.renders {
            *world
                .get_mut::<Visibility>(item.rgb_entity)
                .expect("rgb visibility") = Visibility::Visible;
            *world
                .get_mut::<Visibility>(item.id_entity)
                .expect("id visibility") = Visibility::Hidden;
        }
    }

    /// ID/depth pass configuration on the linear target. With
    /// `subject_only`, every other ID entity is hidden (the
    /// isolated silhouette, as in SAI-025's partition).
    fn show_id(&mut self, depth_pass: bool, subject_only: bool) {
        self.set_target(&self.id_target.clone());
        let world = self.apps.main.world_mut();
        // SAI-078: the appearance-only wave surface never
        // enters a measurement pass, whatever the look is.
        *world
            .get_mut::<Visibility>(self.water_entity)
            .expect("water visibility") = Visibility::Hidden;
        for item in &self.renders {
            *world
                .get_mut::<Visibility>(item.rgb_entity)
                .expect("rgb visibility") = Visibility::Hidden;
            let visible = !subject_only || item.actor_id == SUBJECT_ID;
            *world
                .get_mut::<Visibility>(item.id_entity)
                .expect("id visibility") = if visible {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
            let material = if depth_pass {
                self.depth_material.clone()
            } else {
                item.id_material.clone()
            };
            *world
                .get_mut::<MeshMaterial3d<ProbeMaterial>>(item.id_entity)
                .expect("id material") = MeshMaterial3d(material);
        }
    }

    /// Copies the given target into the mapped CPU buffer and
    /// returns unpadded RGBA bytes (W*H*4). Same readback path
    /// as SAI-024/025; the buffer is reused across renders
    /// because every render is polled to completion first.
    fn readback(&mut self, target: &Handle<Image>) -> Vec<u8> {
        let padded_row = self.padded_row;
        {
            let render_world = self
                .apps
                .sub_apps
                .get(&RenderApp.intern())
                .expect("render sub-app")
                .world();
            let gpu_images = render_world.resource::<RenderAssets<GpuImage>>();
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

    /// One rendered pass in the current configuration, with
    /// submit / GPU-wait / readback times kept separate.
    fn render(&mut self, target: &Handle<Image>) -> (Vec<u8>, Times) {
        let t0 = Instant::now();
        self.apps.update();
        let submit_ms = ms(t0.elapsed());
        let t1 = Instant::now();
        self.poll_wait();
        let gpu_wait_ms = ms(t1.elapsed());
        let t2 = Instant::now();
        let data = self.readback(target);
        let read_ms = ms(t2.elapsed());
        (
            data,
            Times {
                submit_ms,
                gpu_wait_ms,
                read_ms,
            },
        )
    }
}

/// Non-background / distinct-color statistics of an RGB frame.
/// Background is the BLACK clear color; a pixel counts as
/// content when any channel exceeds 8 (8-bit quantization
/// noise guard, declared here rather than hidden).
struct RgbStats {
    content_px: u32,
    distinct_colors: usize,
    mean_luminance: f64,
}

fn rgb_stats(frame: &[u8]) -> RgbStats {
    let mut content_px = 0_u32;
    let mut colors: HashSet<[u8; 3]> = HashSet::new();
    let mut luminance_sum = 0.0_f64;
    for px in frame.as_chunks::<4>().0 {
        if px[0] > 8 || px[1] > 8 || px[2] > 8 {
            content_px += 1;
        }
        colors.insert([px[0], px[1], px[2]]);
        luminance_sum +=
            0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]);
    }
    let count = frame.len() / 4;
    RgbStats {
        content_px,
        distinct_colors: colors.len(),
        mean_luminance: if count > 0 {
            luminance_sum / count as f64
        } else {
            0.0
        },
    }
}

/// Pixels whose RGB triple changed between two frames (any
/// channel, exact byte comparison). Used for the shadow
/// on/off difference: whatever differs is attributable to the
/// shadow toggle because nothing else changes between renders.
fn shadow_diff_px(a: &[u8], b: &[u8]) -> u32 {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(x, y)| x[..3] != y[..3])
        .count() as u32
}

/// Per-actor pixel counts of an ID frame plus the unknown and
/// background counts. An ID is known only when it is the
/// background or an assigned actor; anything else is unknown
/// and must be 0 for a valid mask (SAI-025 format).
struct IdStats {
    counts: BTreeMap<u32, u32>,
    unknown_px: u32,
    background_px: u32,
}

fn id_stats(frame: &[u8], assigned: &[u32]) -> IdStats {
    let mut stats = IdStats {
        counts: BTreeMap::new(),
        unknown_px: 0,
        background_px: 0,
    };
    for px in frame.as_chunks::<4>().0 {
        let id = decode24(px);
        if id == BACKGROUND_ID {
            stats.background_px += 1;
        } else if assigned.contains(&id) {
            *stats.counts.entry(id).or_insert(0) += 1;
        } else {
            stats.unknown_px += 1;
        }
    }
    stats
}

/// Minimum depth (cm) over pixels where the isolated subject
/// silhouette's front ID in the full frame is `front_id`.
/// Depth pixels store millimetres (u24le), reported in cm.
fn occ_depth_min_cm(iso: &[u8], full: &[u8], depth: &[u8], front_id: u32) -> Option<f64> {
    let mut best_mm: Option<u32> = None;
    for (i, px) in iso.as_chunks::<4>().0.iter().enumerate() {
        let off = i * 4;
        if decode24(px) == SUBJECT_ID && decode24(&full[off..off + 4]) == front_id {
            let mm = decode24(&depth[off..off + 4]);
            best_mm = Some(best_mm.map_or(mm, |b| b.min(mm)));
        }
    }
    best_mm.map(|mm| f64::from(mm) / 10.0)
}

fn fmt_bounds(bounds: ([f32; 3], [f32; 3])) -> String {
    let f = |v: [f32; 3]| format!("[{:.3},{:.3},{:.3}]", v[0], v[1], v[2]);
    format!("{}/{}", f(bounds.0), f(bounds.1))
}

/// Runs the bounded procedural smoke: startup row, per-item
/// geometry row, RGB rows (shadows on/off), ID row, depth row,
/// CPU-parity row and a summary row. Returns the process exit
/// code (0 on success; contract rejections print 2 through
/// `main`'s limitation shape, device panics are caught there).
pub fn run_procedural() -> i32 {
    let scene = match build_scene() {
        Ok(scene) => scene,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };
    let total_start = Instant::now();

    // CPU-side geometry evidence before any GPU work: baked
    // bounds and signed volumes per item (descriptor parity).
    let mut items_json: Vec<String> = Vec::new();
    for item in &scene.items {
        let baked = bake(item).expect("validated in build_scene");
        items_json.push(format!(
            "{{\"actor_id\":{},\"name\":\"{}\",\"source\":\"{}\",\"vertices\":{},\"triangles\":{},\"bounds_min_max\":\"{}\",\"signed_volume\":{:.4}}}",
            item.actor_id,
            item.name,
            item.mesh.source,
            baked.positions.len(),
            baked.indices.len() / 3,
            fmt_bounds(baked.bounds()),
            baked.signed_volume()
        ));
    }

    let (mut spike, construct_ms) = ProceduralSpike::new(&scene);
    let first_ms = spike.init_device();

    spike.show_rgb();
    let rgb_target = spike.rgb_target.clone();
    let t_pre = Instant::now();
    for _ in 0..3 {
        let _ = spike.render(&rgb_target);
    }
    let preroll_ms = ms(t_pre.elapsed());
    println!(
        "{{\"row\":\"startup\",\"mode\":\"procedural\",\"construct_ms\":{:.3},\"first_update_ms\":{:.3},\"preroll3_ms\":{:.3},\"arranque_ms\":{:.3},\"frame\":{},\"items\":[{}],\"adapter\":{}}}",
        construct_ms,
        first_ms,
        preroll_ms,
        construct_ms + first_ms + preroll_ms,
        FRAME,
        items_json.join(","),
        spike.adapter_json()
    );

    // RGB with shadows, then shadows off (one settling render
    // is discarded after the toggle), then the diff.
    let (rgb_on, t_on) = spike.render(&rgb_target);
    spike.set_shadows(false);
    let _ = spike.render(&rgb_target);
    let (rgb_off, t_off) = spike.render(&rgb_target);
    let on_stats = rgb_stats(&rgb_on);
    let diff_px = shadow_diff_px(&rgb_on, &rgb_off);
    println!(
        "{{\"row\":\"rgb\",\"mode\":\"procedural\",\"width\":{},\"height\":{},\"content_px\":{},\"distinct_colors\":{},\"mean_luminance_0_255\":{:.3},\"shadow_diff_px\":{},\"shadow_on_total_ms\":{:.3},\"shadow_off_total_ms\":{:.3}}}",
        W,
        H,
        on_stats.content_px,
        on_stats.distinct_colors,
        on_stats.mean_luminance,
        diff_px,
        t_on.submit_ms + t_on.gpu_wait_ms + t_on.read_ms,
        t_off.submit_ms + t_off.gpu_wait_ms + t_off.read_ms
    );

    // ID pass (full + isolated subject) and depth pass (full).
    let id_target = spike.id_target.clone();
    spike.show_id(false, false);
    let (id_full, t_full) = spike.render(&id_target);
    spike.show_id(false, true);
    let (id_iso, _) = spike.render(&id_target);
    spike.show_id(true, false);
    let (depth_full, t_depth) = spike.render(&id_target);

    let assigned: Vec<u32> = scene.items.iter().map(|i| i.actor_id).collect();
    let full_stats = id_stats(&id_full, &assigned);
    let iso_subject_px = id_stats(&id_iso, &assigned)
        .counts
        .get(&SUBJECT_ID)
        .copied()
        .unwrap_or(0);
    let gpu_vis_px = full_stats.counts.get(&SUBJECT_ID).copied().unwrap_or(0);
    let counts_json: Vec<String> = assigned
        .iter()
        .map(|id| format!("\"{}\":{}", id, full_stats.counts.get(id).copied().unwrap_or(0)))
        .collect();
    println!(
        "{{\"row\":\"id_mask\",\"mode\":\"procedural\",\"frame\":{},\"counts_by_actor\":{{{}}},\"background_px\":{},\"unknown_px\":{},\"iso_subject_px\":{},\"gpu_vis_px\":{},\"id_total_ms\":{:.3}}}",
        FRAME,
        counts_json.join(","),
        full_stats.background_px,
        full_stats.unknown_px,
        iso_subject_px,
        gpu_vis_px,
        t_full.submit_ms + t_full.gpu_wait_ms + t_full.read_ms
    );

    let mut depth_min_mm: Option<u32> = None;
    let mut depth_max_mm: Option<u32> = None;
    for px in depth_full.as_chunks::<4>().0 {
        let mm = decode24(px);
        if mm > 0 {
            depth_min_mm = Some(depth_min_mm.map_or(mm, |b| b.min(mm)));
            depth_max_mm = Some(depth_max_mm.map_or(mm, |b| b.max(mm)));
        }
    }
    let occ_depth_cm = occ_depth_min_cm(&id_iso, &id_full, &depth_full, PIER_ID);
    println!(
        "{{\"row\":\"depth\",\"mode\":\"procedural\",\"frame\":{},\"min_cm\":{},\"max_cm\":{},\"occ_depth_cm\":{},\"depth_total_ms\":{:.3}}}",
        FRAME,
        depth_min_mm.map_or_else(|| "null".into(), |v| format!("{:.1}", f64::from(v) / 10.0)),
        depth_max_mm.map_or_else(|| "null".into(), |v| format!("{:.1}", f64::from(v) / 10.0)),
        occ_depth_cm.map_or_else(|| "null".into(), |v| format!("{v:.1}")),
        t_depth.submit_ms + t_depth.gpu_wait_ms + t_depth.read_ms
    );

    // Parity spot-check: GPU isolated/visible counts and
    // occluder depth against the live CPU oracle for the same
    // frame, camera and subject/pier arrangement.
    let gpu_pct = if iso_subject_px > 0 {
        100.0 * gpu_vis_px as f64 / iso_subject_px as f64
    } else {
        0.0
    };
    let cpu_pct = if scene.cpu_iso_px > 0 {
        100.0 * scene.cpu_vis_px as f64 / scene.cpu_iso_px as f64
    } else {
        0.0
    };
    println!(
        "{{\"row\":\"parity\",\"mode\":\"procedural\",\"frame\":{},\"end_cm\":{},\"cpu_iso_px\":{},\"gpu_iso_px\":{},\"delta_iso_px\":{},\"cpu_vis_px\":{},\"gpu_vis_px\":{},\"delta_vis_px\":{},\"cpu_pct\":{:.4},\"gpu_pct\":{:.4},\"delta_pp\":{:.4},\"cpu_occ_depth_cm\":{},\"gpu_occ_depth_cm\":{},\"tolerance\":\"pixels and percentage points; exact pixel equality NOT_RUN\"}}",
        FRAME,
        END_CM,
        scene.cpu_iso_px,
        iso_subject_px,
        iso_subject_px as i64 - scene.cpu_iso_px as i64,
        scene.cpu_vis_px,
        gpu_vis_px,
        gpu_vis_px as i64 - scene.cpu_vis_px as i64,
        cpu_pct,
        gpu_pct,
        gpu_pct - cpu_pct,
        scene
            .cpu_occ_depth_cm
            .map_or_else(|| "null".into(), |v| v.to_string()),
        occ_depth_cm.map_or_else(|| "null".into(), |v| format!("{v:.1}"))
    );
    println!(
        "{{\"row\":\"summary\",\"mode\":\"procedural\",\"frame_clock\":{},\"passes\":[\"rgb_shadows_on\",\"rgb_shadows_off\",\"id_full\",\"id_isolated_subject\",\"depth_full\"],\"unsupported\":[\"transparent_actors\",\"textures\",\"msaa\",\"skeletal_animation\"],\"total_ms\":{:.3}}}",
        FRAME,
        ms(total_start.elapsed())
    );
    0
}

/// Declared look-mode atmosphere clock (SAI-078): every run
/// of the `look` mode uses exactly this seed and time, and
/// reports them in its rows. No wall clock is ever read.
const LOOK_SEED: u64 = 78;
/// Declared look-mode atmosphere instant, seconds.
const LOOK_TIME_S: f64 = 3.0;

/// Smoke-scene material assignments of the look mode,
/// declared here so the evidence rows are reproducible:
/// item name -> catalog material id.
pub(crate) fn look_assignments() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("subject".to_string(), "painted-metal".to_string()),
        ("pier".to_string(), "concrete".to_string()),
        ("ground".to_string(), "concrete".to_string()),
        ("capsule".to_string(), "steel".to_string()),
        ("cylinder".to_string(), "steel".to_string()),
        ("cone".to_string(), "painted-metal".to_string()),
        ("ellipsoid".to_string(), "steel".to_string()),
    ])
}

/// Runs the bounded cinematic-look A/B (SAI-078): the same
/// SAI-072 smoke scene under the `neutral` and
/// `industrial-night` catalog profiles at one declared
/// `(seed, time_s)`. Evidence: per-look RGB statistics and
/// their pixel difference, the geometry fingerprint and CPU
/// oracle numbers (identical across looks by construction
/// and re-measured here), look fingerprints, core SAI-047
/// render fingerprints, and ID-mask counts rendered under
/// both looks (must be identical). Returns the process exit
/// code; catalog/contract rejections print their row and
/// return 2 before any device is created.
#[allow(clippy::too_many_lines)]
pub fn run_look() -> i32 {
    use crate::look::{LookCatalog, LookRequest, resolve_look};
    let standard_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../standard");
    let catalog = match LookCatalog::load(
        &standard_root.join("materials"),
        &standard_root.join("lighting"),
    ) {
        Ok(catalog) => catalog,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };
    let scene = match build_scene() {
        Ok(scene) => scene,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };
    let known_items: Vec<String> = scene.items.iter().map(|i| i.name.clone()).collect();
    let water_preset = match catalog.material("water") {
        Some(preset) => preset.clone(),
        None => {
            println!(
                "{}",
                crate::look::LookError::new(
                    "unknown_material",
                    "material `water` is required by the look mode waves and is not in the look catalog"
                )
                .to_json_row()
            );
            return 2;
        }
    };
    let assignments = look_assignments();
    let request = |lighting_id: &str| LookRequest {
        lighting_id: lighting_id.to_string(),
        assignments: assignments.clone(),
        seed: LOOK_SEED,
        time_s: LOOK_TIME_S,
    };
    let neutral = match resolve_look(&catalog, &request("neutral"), &known_items) {
        Ok(look) => look,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };
    let night = match resolve_look(&catalog, &request("industrial-night"), &known_items) {
        Ok(look) => look,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };

    // CPU-side invariance evidence BEFORE any GPU work: the
    // geometry fingerprint of the baked items and the live
    // CPU oracle numbers for this exact frame. A look is
    // never an input to either computation.
    let geometry_fp = match crate::look::geometry_fingerprint_items(&scene.items) {
        Ok(fp) => fp,
        Err(e) => {
            println!("{}", e.to_json_row());
            return 2;
        }
    };
    let geometry_key =
        crate::look::geometry_key_items(&scene.items).expect("geometry key computed above");
    let render_fp = |look: &crate::look::ResolvedLook| {
        saiakera::planner::render_fingerprint_for(
            &geometry_key,
            &look.lighting.id,
            look.seed,
            look.time_s as f32,
            look.lighting.fog.density_per_m,
            [
                look.lighting.key_light.color_srgb[0] * 255.0,
                look.lighting.key_light.color_srgb[1] * 255.0,
                look.lighting.key_light.color_srgb[2] * 255.0,
            ],
            look.lighting.waves.enabled,
            saiakera::planner::RENDERER_SEMANTIC_VERSION,
        )
    };
    let materials_json = format!(
        "[{}]",
        catalog
            .material_ids()
            .iter()
            .map(|id| format!("\"{id}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    let lighting_json = format!(
        "[{}]",
        catalog
            .lighting_ids()
            .iter()
            .map(|id| format!("\"{id}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    println!(
        "{{\"row\":\"look_geometry\",\"mode\":\"look\",\"frame\":{},\"seed\":{},\"time_s\":{},\"geometry_fingerprint\":\"{}\",\"cpu_iso_px\":{},\"cpu_vis_px\":{},\"neutral_look_fingerprint\":\"{}\",\"night_look_fingerprint\":\"{}\",\"neutral_render_fingerprint\":\"{}\",\"night_render_fingerprint\":\"{}\",\"materials\":{},\"lighting\":{},\"water_preset\":\"{}\"}}",
        FRAME,
        LOOK_SEED,
        LOOK_TIME_S,
        geometry_fp,
        scene.cpu_iso_px,
        scene.cpu_vis_px,
        neutral.fingerprint,
        night.fingerprint,
        render_fp(&neutral),
        render_fp(&night),
        materials_json,
        lighting_json,
        water_preset.id
    );

    let total_start = Instant::now();
    let (mut spike, construct_ms) = ProceduralSpike::new(&scene);
    let first_ms = spike.init_device();
    let rgb_target = spike.rgb_target.clone();
    let id_target = spike.id_target.clone();
    println!(
        "{{\"row\":\"startup\",\"mode\":\"look\",\"construct_ms\":{:.3},\"first_update_ms\":{:.3},\"frame\":{},\"adapter\":{}}}",
        construct_ms,
        first_ms,
        FRAME,
        spike.adapter_json()
    );

    // A: neutral look. RGB, then the ID pass under this look.
    spike.apply_look(&neutral, &water_preset);
    spike.show_rgb();
    let _ = spike.render(&rgb_target);
    let (rgb_neutral, t_neutral) = spike.render(&rgb_target);
    spike.show_id(false, false);
    let (id_neutral, _) = spike.render(&id_target);

    // B: industrial-night look (fog, sweep at t=3s, waves).
    spike.apply_look(&night, &water_preset);
    spike.show_rgb();
    let _ = spike.render(&rgb_target);
    let (rgb_night, t_night) = spike.render(&rgb_target);
    spike.show_id(false, false);
    let (id_night, _) = spike.render(&id_target);
    spike.show_id(false, true);
    let (id_night_iso, _) = spike.render(&id_target);

    let diff_px = shadow_diff_px(&rgb_neutral, &rgb_night);
    let stats_neutral = rgb_stats(&rgb_neutral);
    let stats_night = rgb_stats(&rgb_night);
    println!(
        "{{\"row\":\"look_rgb\",\"mode\":\"look\",\"width\":{},\"height\":{},\"neutral_content_px\":{},\"night_content_px\":{},\"neutral_distinct_colors\":{},\"night_distinct_colors\":{},\"neutral_mean_luminance_0_255\":{:.3},\"night_mean_luminance_0_255\":{:.3},\"ab_diff_px\":{},\"neutral_total_ms\":{:.3},\"night_total_ms\":{:.3}}}",
        W,
        H,
        stats_neutral.content_px,
        stats_night.content_px,
        stats_neutral.distinct_colors,
        stats_night.distinct_colors,
        stats_neutral.mean_luminance,
        stats_night.mean_luminance,
        diff_px,
        t_neutral.submit_ms + t_neutral.gpu_wait_ms + t_neutral.read_ms,
        t_night.submit_ms + t_night.gpu_wait_ms + t_night.read_ms
    );

    let assigned: Vec<u32> = scene.items.iter().map(|i| i.actor_id).collect();
    let counts_neutral = id_stats(&id_neutral, &assigned);
    let counts_night = id_stats(&id_night, &assigned);
    let iso_subject_px = id_stats(&id_night_iso, &assigned)
        .counts
        .get(&SUBJECT_ID)
        .copied()
        .unwrap_or(0);
    let counts_match = counts_neutral.counts == counts_night.counts
        && counts_neutral.background_px == counts_night.background_px;
    let counts_json = |counts: &BTreeMap<u32, u32>| {
        assigned
            .iter()
            .map(|id| format!("\"{}\":{}", id, counts.get(id).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join(",")
    };
    println!(
        "{{\"row\":\"look_id_invariance\",\"mode\":\"look\",\"frame\":{},\"neutral_counts_by_actor\":{{{}}},\"night_counts_by_actor\":{{{}}},\"neutral_background_px\":{},\"night_background_px\":{},\"neutral_unknown_px\":{},\"night_unknown_px\":{},\"iso_subject_px\":{},\"cpu_iso_px\":{},\"counts_identical_across_looks\":{}}}",
        FRAME,
        counts_json(&counts_neutral.counts),
        counts_json(&counts_night.counts),
        counts_neutral.background_px,
        counts_night.background_px,
        counts_neutral.unknown_px,
        counts_night.unknown_px,
        iso_subject_px,
        scene.cpu_iso_px,
        counts_match
    );
    let invariant = counts_match
        && counts_neutral.unknown_px == 0
        && counts_night.unknown_px == 0
        && diff_px > 0;
    println!(
        "{{\"row\":\"summary\",\"mode\":\"look\",\"status\":\"{}\",\"frame_clock\":{},\"passes\":[\"rgb_neutral\",\"id_neutral\",\"rgb_industrial_night\",\"id_industrial_night\",\"id_isolated_subject\"],\"unsupported\":[\"transparent_actors\",\"textures\",\"custom_shaders\",\"msaa\",\"skeletal_animation\"],\"total_ms\":{:.3}}}",
        if invariant { "pass" } else { "fail" },
        FRAME,
        ms(total_start.elapsed())
    );
    if invariant { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_px(v: u32) -> [u8; 4] {
        let b = |x: u32| ((f32::from(x as u8) / 255.0) * 255.0).round() as u8;
        [b(v & 0xff), b((v >> 8) & 0xff), b((v >> 16) & 0xff), 255]
    }

    #[test]
    fn rgb_stats_separate_blank_from_content() {
        let mut frame = vec![0u8; 4 * 4];
        let blank = rgb_stats(&frame);
        assert_eq!(blank.content_px, 0);
        assert_eq!(blank.distinct_colors, 1);
        frame[0..4].copy_from_slice(&[200, 30, 30, 255]);
        let lit = rgb_stats(&frame);
        assert_eq!(lit.content_px, 1);
        assert_eq!(lit.distinct_colors, 2);
        assert!(lit.mean_luminance > 0.0);
    }

    #[test]
    fn shadow_diff_counts_only_changed_pixels() {
        let mut a = vec![0u8; 4 * 3];
        let mut b = a.clone();
        b[4] = 90;
        assert_eq!(shadow_diff_px(&a, &b), 1);
        a.copy_from_slice(&b);
        assert_eq!(shadow_diff_px(&a, &b), 0);
    }

    #[test]
    fn id_stats_counts_assigned_and_unknown() {
        let mut frame = Vec::new();
        for v in [0_u32, 1, 1, 2, 99] {
            frame.extend_from_slice(&encode_px(v));
        }
        let stats = id_stats(&frame, &[1, 2]);
        assert_eq!(stats.background_px, 1);
        assert_eq!(stats.counts.get(&1), Some(&2));
        assert_eq!(stats.counts.get(&2), Some(&1));
        assert_eq!(stats.unknown_px, 1);
    }

    #[test]
    fn occ_depth_uses_front_id_and_reports_cm() {
        let mut iso = Vec::new();
        let mut full = Vec::new();
        let mut depth = Vec::new();
        for (i, f) in [(1_u32, 1_u32), (1, 2), (1, 2)] {
            iso.extend_from_slice(&encode_px(i));
            full.extend_from_slice(&encode_px(f));
            depth.extend_from_slice(&encode_px(5490));
        }
        assert_eq!(occ_depth_min_cm(&iso, &full, &depth, 2), Some(549.0));
        assert_eq!(occ_depth_min_cm(&iso, &full, &depth, 3), None);
    }
}
