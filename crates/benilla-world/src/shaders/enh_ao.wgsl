// Fork enhancement (`benilla_enhanced::ambient_occlusion`): screen-space ambient occlusion. The
// reference has none. Two passes, both full screen:
//   gather:    at half resolution, the scene depth to an occlusion factor (the Scalable Ambient
//              Obscurance estimator, McGuire et al. 2012), normals rebuilt from depth
//   composite: the four nearest factors, weighted by depth, multiplied onto the scene colour
// The gather is the cost, 17 depth reads a pixel, so it runs on a quarter of the pixels.
// It runs after the opaque pass and before the blended one, so water, particles and glows are not
// darkened. Bevy's own SSAO is not used: it refuses multisampling and feeds only bevy's lighting.

#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import bevy_render::view::View

@group(0) @binding(0) var<uniform> view: View;
#ifdef MULTISAMPLED
@group(0) @binding(1) var depth_tex: texture_depth_multisampled_2d;
#else
@group(0) @binding(1) var depth_tex: texture_depth_2d;
#endif
#ifdef AO_COMPOSITE
@group(0) @binding(2) var ao_tex: texture_2d<f32>;
#endif

// The world radius occlusion is gathered over, in yards: about half a character's height.
const RADIUS: f32 = 1.1;
const SAMPLES: i32 = 12;
// Turns of the sampling spiral; 7 leaves no two of 12 samples on one ray.
const TURNS: f32 = 7.0;
// Past this view depth the effect has faded out: distant pixels are fogged, and a radius under
// two pixels only makes noise.
const FADE_START: f32 = 45.0;
const FADE_END: f32 = 75.0;

// The view-space position of a full-resolution pixel off the depth buffer; far behind the eye for
// the sky.
fn view_pos(px: vec2<i32>) -> vec3<f32> {
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let c = clamp(px, vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(depth_tex, c, 0);
    if (depth <= 0.0) {
        return vec3<f32>(0.0, 0.0, -1.0e6);
    }
    let uv = (vec2<f32>(c) + vec2<f32>(0.5)) / vec2<f32>(dims);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let h = view.view_from_clip * vec4<f32>(ndc, depth, 1.0);
    return h.xyz / h.w;
}

#ifndef AO_COMPOSITE
@fragment
fn fs_gather(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    // This target is half the scene's size: its pixel `half` stands for scene pixel `2 * half`.
    let half = vec2<i32>(in.position.xy);
    let px = half * 2;
    let P = view_pos(px);
    let eye_z = -P.z;
    if (eye_z > FADE_END) {
        return vec4<f32>(1.0);
    }
    // The face normal from the neighbours nearer in depth on each axis, so a silhouette does not
    // bend it.
    let Pl = view_pos(px + vec2<i32>(-1, 0));
    let Pr = view_pos(px + vec2<i32>(1, 0));
    let Pu = view_pos(px + vec2<i32>(0, -1));
    let Pd = view_pos(px + vec2<i32>(0, 1));
    let dx = select(Pr - P, P - Pl, abs(Pl.z - P.z) < abs(Pr.z - P.z));
    let dy = select(Pd - P, P - Pu, abs(Pu.z - P.z) < abs(Pd.z - P.z));
    var n = normalize(cross(dy, dx));
    if (dot(n, P) > 0.0) {
        n = -n;
    }

    let dims = vec2<f32>(textureDimensions(depth_tex));
    // Pixels one yard spans at this depth.
    let px_per_yard = view.clip_from_view[1][1] * 0.5 * dims.y / eye_z;
    let r_px = min(RADIUS * px_per_yard, 0.12 * dims.y);
    if (r_px < 2.0) {
        return vec4<f32>(1.0);
    }
    // A 2x2-periodic rotation, which the composite's four taps average out.
    let cell = vec2<u32>(half) & vec2<u32>(1u);
    let phase = f32(cell.x + cell.y * 2u) * (6.2831853 / 4.0);
    // The bias keeps a flat surface from occluding itself where depth precision runs out.
    let bias = 0.015 + 0.0015 * eye_z;
    let r2 = RADIUS * RADIUS;
    var sum = 0.0;
    for (var i = 0; i < SAMPLES; i = i + 1) {
        let alpha = (f32(i) + 0.5) / f32(SAMPLES);
        let theta = alpha * TURNS * 6.2831853 + phase;
        let offset = vec2<i32>(round(alpha * r_px * vec2<f32>(cos(theta), sin(theta))));
        let v = view_pos(px + offset) - P;
        let vv = dot(v, v);
        let vn = dot(v, n);
        let f = max(r2 - vv, 0.0);
        sum += f * f * f * max((vn - bias) / (vv + 0.01), 0.0);
    }
    let occluded = sum * 5.0 / (r2 * r2 * r2 * f32(SAMPLES));
    let ao = max(1.0 - occluded, 0.0);
    return vec4<f32>(mix(ao, 1.0, smoothstep(FADE_START, FADE_END, eye_z)));
}
#else
@fragment
fn fs_composite(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.position.xy);
    let dims = vec2<i32>(textureDimensions(ao_tex));
    let z0 = view_pos(px).z;
    // The four half-resolution factors around this pixel. One across a depth edge does not
    // count: occlusion stays on its own surface.
    let reach = 0.2 + 0.03 * abs(z0);
    let base = (px + vec2<i32>(1)) / 2 - vec2<i32>(1);
    var sum = 0.0;
    var weight = 0.0;
    for (var y = 0; y < 2; y = y + 1) {
        for (var x = 0; x < 2; x = x + 1) {
            let q = clamp(base + vec2<i32>(x, y), vec2<i32>(0), dims - vec2<i32>(1));
            let w = max(1.0 - abs(view_pos(q * 2).z - z0) / reach, 0.0);
            sum += textureLoad(ao_tex, q, 0).r * w;
            weight += w;
        }
    }
    var ao = textureLoad(ao_tex, clamp(px / 2, vec2<i32>(0), dims - vec2<i32>(1)), 0).r;
    if (weight > 0.0) {
        ao = sum / weight;
    }
    // The strength arrives in thousandths, since a shader def carries no float.
    let strength = f32(#{ENH_AO_STRENGTH}) / 1000.0;
    // Multiplied onto the scene by the pipeline's blend; under the debug switch it replaces it.
    return vec4<f32>(vec3<f32>(mix(1.0, ao, strength)), 1.0);
}
#endif
