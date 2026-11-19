// Fork enhancement (`benilla_enhanced::light_shafts`): sunlight scattered in the air, so the
// shadows the sun's map holds show as shafts between lit and shaded air. The reference has none.
// Two passes, both full screen:
//   gather:    at half resolution, a march from the eye to the scene's depth, counting how much
//              of the ray the sun reaches, weighted by how nearly the ray looks into the sun
//   composite: the four nearest amounts, weighted by depth, added in the sun's colour
// The gather is the cost, 16 shadow-map reads a pixel, so it runs on a quarter of the pixels.
// It runs after the blended pass, so water carries shafts too. Bevy's volumetric fog is not used:
// it lights a fog volume by bevy's own light and would stack a second fog on the reference's.

#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import bevy_render::view::View
#import bevy_pbr::mesh_view_types::Lights

@group(0) @binding(0) var<uniform> view: View;
#ifdef MULTISAMPLED
@group(0) @binding(1) var depth_tex: texture_depth_multisampled_2d;
#else
@group(0) @binding(1) var depth_tex: texture_depth_2d;
#endif
@group(0) @binding(2) var<uniform> lights: Lights;
@group(0) @binding(3) var sun_maps: texture_depth_2d_array;
@group(0) @binding(4) var sun_maps_cmp: sampler_comparison;
// The first rows of the shared global light (`lighting::global_light`), row for row.
struct WowLightHead {
    light_ambient: vec4<f32>,
    light_diffuse: vec4<f32>, // rgb = the sun's colour, gamma
    light_sun: vec4<f32>,     // xyz = the sun's travel direction
}
@group(0) @binding(5) var<storage, read> wow_light: WowLightHead;
#ifdef SHAFT_COMPOSITE
@group(0) @binding(6) var shaft_tex: texture_2d<f32>;
#endif

const STEPS: i32 = 16;
// The march ends here, in yards: past it the shadow map's cascades are too coarse to shape air.
const REACH: f32 = 140.0;
// Henyey-Greenstein asymmetry: the air scatters mostly forward, so shafts show towards the sun
// and the view away from it keeps the reference's frame.
const FORWARD: f32 = 0.6;
// The stored amount is this many times the lit share: the share is small off the sun's axis, and
// the target's eight bits would band it.
const GAIN: f32 = 3.0;

// View-space position of a full-resolution pixel, and whether it is sky.
fn view_pos(px: vec2<i32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let c = clamp(px, vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(depth_tex, c, 0);
    let uv = (vec2<f32>(c) + vec2<f32>(0.5)) / vec2<f32>(dims);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    // The sky has no depth; its ray runs the whole reach.
    let h = view.view_from_clip * vec4<f32>(ndc, max(depth, 1.0e-6), 1.0);
    return vec4<f32>(h.xyz / h.w, select(0.0, 1.0, depth <= 0.0));
}

#ifndef SHAFT_COMPOSITE
// The sun's visibility at a point in the air: one filtered tap, no bias, since air has no
// surface to self-shadow.
fn sun_reaches(world: vec3<f32>, eye_z: f32) -> f32 {
    let light = &lights.directional_lights[0];
    let count = (*light).num_cascades;
    var ci = count;
    for (var i = 0u; i < count; i = i + 1u) {
        if (eye_z < (*light).cascades[i].far_bound) {
            ci = i;
            break;
        }
    }
    if (ci >= count) {
        return 1.0;
    }
    let clip = (*light).cascades[ci].clip_from_world * vec4<f32>(world, 1.0);
    let ndc = clip.xyz / clip.w;
    if (any(ndc.xy < vec2<f32>(-1.0)) || ndc.z < 0.0 || any(ndc > vec3<f32>(1.0))) {
        return 1.0;
    }
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    let layer = i32((*light).depth_texture_base_index + ci);
    return textureSampleCompareLevel(sun_maps, sun_maps_cmp, uv, layer, ndc.z);
}

@fragment
fn fs_gather(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    if (lights.n_directional_lights == 0u) {
        return vec4<f32>(0.0);
    }
    // This target is half the scene's size: its pixel `half` stands for scene pixel `2 * half`.
    let half = vec2<i32>(in.position.xy);
    let P = view_pos(half * 2);
    let dist = length(P.xyz);
    let dir_view = P.xyz / max(dist, 1.0e-4);
    let len = min(mix(dist, REACH, P.w), REACH);
    // A 2x2-periodic start offset, which the composite's four taps average out.
    let cell = vec2<u32>(half) & vec2<u32>(1u);
    let jitter = (f32((cell.x + cell.y * 2u) * 3u % 4u) + 0.5) / 4.0;
    let world_from_view = view.world_from_view;
    var lit = 0.0;
    for (var i = 0; i < STEPS; i = i + 1) {
        let t = (f32(i) + jitter) / f32(STEPS) * len;
        let p_view = dir_view * t;
        let p_world = (world_from_view * vec4<f32>(p_view, 1.0)).xyz;
        lit += sun_reaches(p_world, -p_view.z);
    }
    // The lit length of the ray as a share of the reach.
    let lit_share = lit / f32(STEPS) * len / REACH;
    let dir_world = normalize((world_from_view * vec4<f32>(dir_view, 0.0)).xyz);
    let cos_sun = dot(dir_world, -normalize(wow_light.light_sun.xyz));
    let g = FORWARD;
    // Normalised to 1 looking straight into the sun.
    let phase = pow((1.0 - g) * (1.0 - g) / (1.0 + g * g - 2.0 * g * cos_sun), 1.5);
    return vec4<f32>(clamp(lit_share * phase * GAIN, 0.0, 1.0));
}
#else
@fragment
fn fs_composite(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.position.xy);
    let dims = vec2<i32>(textureDimensions(shaft_tex));
    let z0 = view_pos(px).z;
    // The four half-resolution amounts around this pixel. One across a depth edge does not
    // count, or a near trunk would glow at its rim.
    let reach = 0.5 + 0.1 * abs(z0);
    let base = (px + vec2<i32>(1)) / 2 - vec2<i32>(1);
    var sum = 0.0;
    var weight = 0.0;
    for (var y = 0; y < 2; y = y + 1) {
        for (var x = 0; x < 2; x = x + 1) {
            let q = clamp(base + vec2<i32>(x, y), vec2<i32>(0), dims - vec2<i32>(1));
            let w = max(1.0 - abs(view_pos(q * 2).z - z0) / reach, 0.0);
            sum += textureLoad(shaft_tex, q, 0).r * w;
            weight += w;
        }
    }
    var amount = textureLoad(shaft_tex, clamp(px / 2, vec2<i32>(0), dims - vec2<i32>(1)), 0).r;
    if (weight > 0.0) {
        amount = sum / weight;
    }
    // The strength arrives in thousandths, since a shader def carries no float. The shadow sun's
    // blue channel is the day share (`enhanced_sun::aim_sun`): no shafts at night.
    let strength = f32(#{ENH_SHAFT_STRENGTH}) / 1000.0;
    var day = 0.0;
    if (lights.n_directional_lights > 0u) {
        day = lights.directional_lights[0].color.b;
    }
    // Added to the scene by the pipeline's blend.
    return vec4<f32>(wow_light.light_diffuse.rgb * (amount * strength * day), 0.0);
}
#endif
