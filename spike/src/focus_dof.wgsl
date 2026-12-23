// SAI-194 spike-owned depth-of-field gather pass.
//
// Replaces the builtin Gaussian scatter for the focus
// protocol: each pixel gathers neighbours within twice
// its circle of confusion, with depth-ordered acceptance
// (a farther neighbour is always accepted; a nearer
// neighbour only when its own CoC reaches the tap).
// This prevents the background pixel outside a sharp
// edge from being contaminated by the foreground (which
// crushed the edge gradient at the true focal plane with
// the builtin kernel), while an out-of-focus foreground
// pixel still gathers the farther background and blurs.
// CoC math mirrors bevy_post_process 0.19 dof.wgsl.
//
// SAI-208: this shader is the spike-owned custom gather
// capability (`sai194_gather_v2`) only. It is a distinct
// capability from Bevy's builtin Gaussian depth mapping
// (`bevy_gaussian`); evidence reports the two verdicts
// separately and neither pass's outcome implies the other.

#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import bevy_pbr::mesh_view_bindings::view
#import bevy_pbr::view_transformations::depth_ndc_to_view_z

struct SaiDofParams {
    focal_distance: f32,
    focal_length: f32,
    coc_scale_factor: f32,
    max_circle_of_confusion_diameter: f32,
    max_depth: f32,
    pad_a: u32,
    pad_b: u32,
    pad_c: u32,
}

// @group(0) @binding(0) is `mesh_view_bindings::view`.
@group(0) @binding(1) var depth_texture: texture_depth_2d;
@group(0) @binding(2) var color_texture: texture_2d<f32>;
@group(1) @binding(0) var<uniform> params: SaiDofParams;
@group(1) @binding(1) var color_sampler: sampler;

const EPSILON: f32 = 1.19209290e-07;

// Returns (view depth in metres, CoC diameter in pixels)
// for the texel at `coord` (clamped to the depth texture).
fn depth_and_coc(coord: vec2<i32>, depth_dims: vec2<u32>, frame_height: f32) -> vec2<f32> {
    let c = clamp(coord, vec2<i32>(0), vec2<i32>(depth_dims) - vec2<i32>(1));
    let raw_depth = textureLoad(depth_texture, c, 0);
    let depth = min(-depth_ndc_to_view_z(raw_depth), params.max_depth);
    let cand = params.coc_scale_factor * abs(depth - params.focal_distance)
        / (depth * max(params.focal_distance - params.focal_length, EPSILON));
    return vec2<f32>(depth, clamp(cand * frame_height, 0.0, params.max_circle_of_confusion_diameter));
}

@fragment
fn sai_dof(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let color_dims = textureDimensions(color_texture);
    let depth_dims = textureDimensions(depth_texture);
    let coord = vec2<i32>(floor(in.position.xy));
    let center = depth_and_coc(coord, depth_dims, f32(color_dims.y));
    let depth_c = center.x;
    let radius = center.y * 2.0;

    var sum = vec3<f32>(0.0);
    var weight_sum = 0.0;
    for (var t = 0u; t <= 24u; t += 1u) {
        var offset = vec2<f32>(0.0);
        if (t > 0u) {
            let frac = 0.25 + 0.75 * f32((t - 1u) % 4u) / 3.0;
            let ang = f32(t) * 2.399963;
            offset = radius * frac * vec2<f32>(cos(ang), sin(ang));
        }
        let dist = length(offset);
        let ncoord = vec2<i32>(floor(in.position.xy + offset + vec2<f32>(0.5)));
        let neighbour = depth_and_coc(ncoord, depth_dims, f32(color_dims.y));
        var accept = clamp((neighbour.y + 0.5 - dist) / 1.0, 0.0, 1.0);
        if (neighbour.x >= depth_c) {
            accept = 1.0;
        }
        let tent = max(1.0 - dist / (radius + 1.0), 0.0);
        let weight = tent * accept;
        let nuv = (vec2<f32>(floor(in.position.xy + offset + vec2<f32>(0.5))) + vec2<f32>(0.5))
            / vec2<f32>(color_dims);
        sum += textureSampleLevel(color_texture, color_sampler, nuv, 0.0).rgb * weight;
        weight_sum += weight;
    }
    if (weight_sum <= 0.0) {
        return textureSampleLevel(color_texture, color_sampler, in.position.xy / vec2<f32>(color_dims), 0.0);
    }
    return vec4<f32>(sum / weight_sum, 1.0);
}
