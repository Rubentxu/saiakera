//! Typed cartoon-ink GPU adapter (SAI-186): the optional
//! Bevy consumer of the shared `saiakera::toon` descriptor.
//!
//! What runs on the device, honestly scoped:
//!
//! - The typed settings resolve from the same descriptor
//!   the portable consumer uses (`cartoon_ink_settings`),
//!   validated against the same bounds. No user-supplied
//!   shader text exists: the only shader here is the
//!   adapter-owned ink fragment below, a back-face ink
//!   material in the proven `ProbeMaterial` pattern.
//! - Ink is an inverted-hull pass: one hull entity per
//!   scene item, its mesh baked expanded about the item
//!   centroid by the declared [`INK_SCALE`], drawn with the
//!   ink material whose pipeline culls front faces and
//!   paints the settings ink colour on back faces. The rim
//!   that survives around the silhouette is the device ink.
//! - The three-band quantization is *not* claimed on the
//!   GPU: it is measured by the portable consumer over the
//!   mesh-view normals. This adapter reports it under
//!   `unsupported` instead of implying a GPU band pass.
//!
//! Disabling ink is structural, not a flag checked per
//! frame: the `toon` mode renders its disabled phase
//! before any hull entity or ink material handle exists,
//! and reports those counts (zero) in its plan row.

use std::sync::OnceLock;

use bevy::asset::Asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{Material, MaterialPipeline, MaterialPipelineKey};
use bevy::reflect::TypePath;
use bevy::render::render_resource::AsBindGroup;
use bevy::render::render_resource::{
    Face, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::{Shader, ShaderRef};

use saiakera::toon::{ToonError, ToonSettings, cartoon_ink_settings, pass_plan};

/// Hull expansion factor about each item origin. The
/// portable pass owns the exact pixel rule (AC2); on the
/// device the hull scale is the declared adapter analogue,
/// reported verbatim in every `toon` row.
pub const INK_SCALE: f32 = 1.07;

/// Adapter-owned ink fragment shader: paints the uniform
/// ink colour. Front faces are culled by the pipeline
/// specialization below (the inverted-hull rim); written
/// by this adapter, never by a user.
pub(crate) const INK_WGSL: &str = r#"
#import bevy_pbr::forward_io::{VertexOutput, FragmentOutput};

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> ink_r: f32;
@group(#{MATERIAL_BIND_GROUP}) @binding(1) var<uniform> ink_g: f32;
@group(#{MATERIAL_BIND_GROUP}) @binding(2) var<uniform> ink_b: f32;

@fragment
fn fragment(in: VertexOutput) -> FragmentOutput {
    var out: FragmentOutput;
    out.color = vec4<f32>(ink_r, ink_g, ink_b, 1.0);
    return out;
}
"#;

pub(crate) static INK_SHADER: OnceLock<bevy::asset::Handle<Shader>> = OnceLock::new();

/// The ink material: one shared handle for every hull,
/// carrying the resolved settings ink colour (linear
/// channels as three scalar uniforms: a `[f32; 4]` array
/// field trips encase's stride rule on this Bevy version).
#[derive(AsBindGroup, Debug, Clone, Asset, TypePath)]
pub(crate) struct InkMaterial {
    #[uniform(0)]
    pub(crate) ink_r: f32,
    #[uniform(1)]
    pub(crate) ink_g: f32,
    #[uniform(2)]
    pub(crate) ink_b: f32,
}

impl Material for InkMaterial {
    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Cull front faces: only the hull back faces draw,
        // visible as the ink rim around the silhouette.
        descriptor.primitive.cull_mode = Some(Face::Front);
        Ok(())
    }

    fn fragment_shader() -> ShaderRef {
        ShaderRef::Handle(
            INK_SHADER
                .get()
                .expect("ink shader registered in ProceduralSpike::new")
                .clone(),
        )
    }
}

/// Resolves and validates the typed toon settings this
/// adapter runs: the shared descriptor defaults, refused
/// typed when any bound fails (no fallback look).
pub fn resolve_toon_settings() -> Result<ToonSettings, ToonError> {
    let settings = cartoon_ink_settings();
    settings.validate()?;
    Ok(settings)
}

/// The pass/buffer plan at the spike surface width, from
/// the shared portable plan: the GPU adapter adds its hull
/// pass name to the same vocabulary.
pub fn toon_pass_plan(settings: &ToonSettings) -> saiakera::toon::ToonPassPlan {
    pass_plan(settings, crate::W)
}

/// Registers the ink shader asset in a constructed app and
/// publishes its handle for the material hook. Called once
/// per process, beside the probe shader registration.
pub(crate) fn register_ink_shader(
    world: &mut bevy::ecs::world::World,
) -> bevy::asset::Handle<Shader> {
    use bevy::asset::Assets;
    let handle = world
        .resource_mut::<Assets<Shader>>()
        .add(Shader::from_wgsl(INK_WGSL, "sai186_toon_ink.wgsl"));
    let _ = INK_SHADER.set(handle.clone());
    handle
}
