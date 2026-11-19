// Fork enhancement (`benilla_enhanced::water_reflections`): the opaque scene, copied where the
// water pass can read it. Colour in rgb, as the gamma bytes the scene holds; the eye depth in
// yards in alpha, which `liquid.wgsl` marches its reflection rays against.

#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import bevy_render::view::View

@group(0) @binding(0) var<uniform> view: View;
#ifdef MULTISAMPLED
@group(0) @binding(1) var depth_tex: texture_depth_multisampled_2d;
#else
@group(0) @binding(1) var depth_tex: texture_depth_2d;
#endif
@group(0) @binding(2) var scene_tex: texture_2d<f32>;
@group(0) @binding(3) var scene_samp: sampler;

// The alpha a sky pixel stores: farther than any ray is marched.
const SKY_DEPTH: f32 = 60000.0;

@fragment
fn fs_copy(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(scene_tex, scene_samp, in.uv, 0.0).rgb;
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let px = clamp(vec2<i32>(in.uv * vec2<f32>(dims)), vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(depth_tex, px, 0);
    var eye_z = SKY_DEPTH;
    if (depth > 0.0) {
        let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
        let h = view.view_from_clip * vec4<f32>(ndc, depth, 1.0);
        eye_z = min(-h.z / h.w, SKY_DEPTH);
    }
    return vec4<f32>(color, eye_z);
}
