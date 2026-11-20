// Terrain splat shader: a custom vertex and fragment stage on Bevy's StandardMaterial. Blends up to
// four tiled layers by a per-chunk alpha map, lit as the reference's fixed-function terrain:
//   diffuse  = clamp(ambient (row 1) + diffuse (row 0)·max(N·L, 0) + Σ point·att·N·L), evaluated
//     and clamped per vertex (GL T&L), Gouraud-interpolated, modulated 1× into the texture;
//   specular = clamp(row 9 · max(N·H, 0)^20) per vertex (local viewer), times the sheen mask (the
//     `_s` texture's per-texel alpha, blended like the colour), added after the modulate.
// Evaluated per pixel, or unmasked, the near-white row 9 would wash lit ground to cream.
//
// Bevy's `VertexOutput` has no slot for the interpolated specular, so the vertex transform and IO
// struct are our own and `main_pass_post_lighting_processing` is dropped; fog is in-shader.

#import bevy_pbr::{
    mesh_functions,
    forward_io::Vertex,
    view_transformations::position_world_to_clip,
    mesh_view_bindings::view,
}
#ifdef WOW_ENH_SUN_SHADOW
#import bevy_pbr::{shadows::fetch_directional_shadow, mesh_view_bindings::lights}
#endif

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var layer_array: texture_2d_array<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(104) var alpha_array: texture_2d_array<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(105) var splat_samp: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(110) var shadow_array: texture_2d_array<f32>;
// Fork enhancement (`benilla_enhanced::normal_maps`): the pack's generated normal maps, parallel
// to `layer_array`; bevy's fallback with the maps off, read only under WOW_ENH_NORMAL_MAP.
@group(#{MATERIAL_BIND_GROUP}) @binding(111) var normal_array: texture_2d_array<f32>;

// Per-tile Vec4 uniforms, packed into one buffer (binding 106); the field order must match the Rust
// `TerrainExtension`. params.x = layer tiling factor; yzw unused.
struct TerrainParams {
    params: vec4<f32>,
};
@group(#{MATERIAL_BIND_GROUP}) @binding(106) var<uniform> t: TerrainParams;

// The shared global light (`lighting::global_light`), updated in place once a frame; this mirrors
// its row layout, which must match.
struct WowLight {
    light_ambient: vec4<f32>, // rgb = row 1 ambient; w = Mod2x scale (×1).
    light_diffuse: vec4<f32>, // rgb = row 0 sun diffuse; w = clamp-light flag (>0.5 ⇒ saturate).
    light_sun: vec4<f32>,     // xyz = world-space sun travel direction (to-light = −xyz); w unused.
    light_spec: vec4<f32>,    // rgb = row 9 specular color; w = shininess (20). rgb == 0 disables.
    fog_color: vec4<f32>,     // rgb = row 7 fog (raw, gamma 0..1); w = enable (>0.5 ⇒ blend).
    fog_params: vec4<f32>,    // x = fog_start yd; y = fog_end yd; z unused; w = farclip wall.
    _sh: array<vec4<f32>, 6>, // rows 6-11: model SH coefficients, unread by terrain.
    sh_c16: vec4<f32>,        // row 12: xyz = the models' c16 quad band; w free.
    _water: array<vec4<f32>, 4>, // rows 13-16: liquid swatches, unread by terrain.
    grade: vec4<f32>,         // row 17: reserved, layout only.
    _wmo_fog: array<vec4<f32>, 2>, // rows 18-19: interior fog, unread by terrain.
    // The dynamic point-light table (`global_light::build_light_data`): row 20 `.x` = live count,
    // then two rows per light, `[pos.xyz, range]` and `[rgb, 0]`.
    point_count: vec4<f32>,
    points: array<vec4<f32>, 512>,
};
@group(#{MATERIAL_BIND_GROUP}) @binding(90) var<storage, read> wow_light: WowLight;

// The vertex-to-fragment payload; `specular` is clamped per vertex, then Gouraud-interpolated.
struct TerrainVsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv_b: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) specular: vec3<f32>,
    // The Gouraud diffuse, summed and clamped per vertex as GL T&L does: an over-gamut light (a
    // carried torch is (1.4, 0.87, 0.40)) saturates one vertex and falls off linearly from it,
    // where clamping per pixel would pin a wide plateau at white.
    @location(6) primary: vec3<f32>,
#ifdef WOW_ENH_PIXEL_LIGHT
    // Fork enhancement: the MCNR normal, for the per-pixel light.
    @location(1) world_normal: vec3<f32>,
#endif
}

// Terrain's point-light candidacy half-width (yd): `w + 10`, `w` being the chunk's bounding-sphere
// radius `sqrt(2·16.666666² + (zExtent/2)²)`, 23.570166 on flat ground (constant at `0x68dfac`).
// This takes the flat `w` everywhere, so steep chunks gather slightly narrower than the reference;
// the lights that differ are 33 yd out or more, where att ≈ 0.02.
const TERRAIN_REACH: f32 = 33.570166;

// The dynamic point-light term. The reference commits at most three point lights per draw, the
// nearest by squared distance to the receiving unit, into GL slots 1-3; terrain's unit is the MCNK
// chunk, so `anchor` is its cell centre. Candidacy is a 20-yd spatial-hash sweep over
// `[floor((c - w - 10)/20), floor((c + w + 10)/20)]`, a Chebyshev box (`w` is `chunk+0x68`,
// copied at `0x71bc47`) of half-width `w + 10`, at least `TERRAIN_REACH`. A committed light is
// diffuse only (the ambient and specular slots are zeroed at `0x71c7e3`), falls off as
// `1/(0.7·d + 0.03·d²)` on the vertex normal, and has no distance cutoff. The M2 lane in
// wow_model.wgsl uses the packed per-light range: the lanes differ on purpose.
fn point_light_sum(P: vec3<f32>, N: vec3<f32>, anchor: vec3<f32>) -> vec3<f32> {
    let count = u32(wow_light.point_count.x);
    var sel = array<u32, 3>(0u, 0u, 0u);
    var sd = array<f32, 3>(1e30, 1e30, 1e30);
    for (var i = 0u; i < count; i = i + 1u) {
        let pos_range = wow_light.points[2u * i];
        let dv = pos_range.xyz - anchor;
        let d2 = dot(dv, dv);
        // The hash sweep is horizontal (the grid keys on WoW x/y = Bevy z/x) and has no vertical
        // bound; ranking below is the full 3-D distance, as `0x71bf90` does.
        if (max(abs(dv.x), abs(dv.z)) > TERRAIN_REACH) {
            continue;
        }
        if (d2 < sd[0]) {
            sd[2] = sd[1]; sel[2] = sel[1];
            sd[1] = sd[0]; sel[1] = sel[0];
            sd[0] = d2; sel[0] = i;
        } else if (d2 < sd[1]) {
            sd[2] = sd[1]; sel[2] = sel[1];
            sd[1] = d2; sel[1] = i;
        } else if (d2 < sd[2]) {
            sd[2] = d2; sel[2] = i;
        }
    }
    var sum = vec3<f32>(0.0);
    for (var s = 0u; s < 3u; s = s + 1u) {
        if (sd[s] > 9.9e29) {
            break;
        }
        let pos_range = wow_light.points[2u * sel[s]];
        let to_light = pos_range.xyz - P;
        let d = length(to_light);
        let atten = 1.0 / (0.7 * d + 0.03 * d * d);
        let nl = max(dot(N, to_light / max(d, 1e-4)), 0.0);
        sum += wow_light.points[2u * sel[s] + 1u].rgb * (atten * nl);
    }
    return sum;
}

// The MCNK chunk cell centre under a world point: the reference's light anchor, the chunk's world
// AABB centre `CMapChunk+0x5c..0x64` (written by `0x6b0e50`). The grid is fixed world-wide (chunk
// 533.33333/16 yd, half-extent 32 tiles) and symmetric, and WoW x/y are Bevy −z/−x, so snapping
// Bevy x/z lands on the same cells; wow_model.wgsl mirrors it for clutter.
// The anchor height is the vertex's own y, not the chunk's mid-height `(minH + maxH)/2`, so on
// relief one chunk's vertices can select different lights: the per-chunk constant is not plumbed
// to the vertex stage. On flat ground the two agree.
fn mcnk_cell_anchor(P: vec3<f32>) -> vec3<f32> {
    let cell = 533.33333 / 16.0;
    let half = 32.0 * 533.33333;
    let ix = floor((half + P.x) / cell);
    let iz = floor((half + P.z) / cell);
    return vec3<f32>((ix + 0.5) * cell - half, P.y, (iz + 0.5) * cell - half);
}

// The sun sheen at P on normal n: white material, row-9 colour, shininess `light_spec.w` (20),
// local viewer, clamped.
fn sun_sheen(P: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let l = -normalize(wow_light.light_sun.xyz); // to-light (the sun travels along +light_sun)
    let v = normalize(view.world_position.xyz - P); // to-eye (local viewer)
    let h = normalize(l + v);
    let ndoth = max(dot(n, h), 0.0);
    return clamp(wow_light.light_spec.rgb * pow(ndoth, wow_light.light_spec.w), vec3<f32>(0.0), vec3<f32>(1.0));
}

// The whole diffuse sum at P on normal n, clamped: ambient, sun N·L, and the chunk's three
// nearest point lights with their over-gamut colours raw. `sun_vis` is the sun's visibility, 1.0
// for the reference, whose terrain shadow is the baked MCSH bit alone.
fn diffuse_sum(P: vec3<f32>, n: vec3<f32>, sun_vis: f32) -> vec3<f32> {
    let l = -normalize(wow_light.light_sun.xyz);
    let ndotl = max(dot(n, l), 0.0) * sun_vis;
    let points = point_light_sum(P, n, mcnk_cell_anchor(P));
    return clamp(
        wow_light.light_ambient.rgb + wow_light.light_diffuse.rgb * ndotl + points,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

#ifdef WOW_ENH_BUMP
// Fork enhancement (`benilla_enhanced::bump`): relief from the texel's own brightness, since the
// 1.12 textures carry no normal map. The brightness is read as a height and the normal tilts
// down its slope, by screen-space derivatives of the height and the position (Mikkelsen, "Bump
// Mapping Unparametrized Surfaces on the GPU"), so no tangents are needed. `h` is that
// brightness, 0 to 1; the strength arrives in thousandths, since a shader def carries no float.
fn enh_bump(n: vec3<f32>, P: vec3<f32>, h: f32) -> vec3<f32> {
    let dpx = dpdx(P);
    let dpy = dpdy(P);
    let r1 = cross(dpy, n);
    let r2 = cross(n, dpx);
    let det = dot(dpx, r1);
    let slope = sign(det) * (dpdx(h) * r1 + dpdy(h) * r2);
    // A brightness step of 1.0 stands for this many yards of height at strength 1.
    let depth = 0.06 * f32(#{ENH_BUMP_STRENGTH}) / 1000.0;
    let bumped = abs(det) * n - depth * slope;
    let len2 = dot(bumped, bumped);
    // A degenerate footprint (a pixel edge-on to its surface) keeps the smooth normal.
    return select(n, bumped * inverseSqrt(max(len2, 1e-20)), len2 > 1e-20);
}
#endif

#ifdef WOW_ENH_NORMAL_MAP
// Fork enhancement (`docs/ENHANCED_ASSETS.md`): the pack's generated tangent-space map `m`,
// applied on the same tangent-free path as `enh_bump`: the frame comes from screen-space
// derivatives of the position and the sampling UV (Schüler, "Normal Mapping Without Precomputed
// Tangents"), so the 1.12 meshes still carry none. The generator writes green up the image while
// the derived bitangent runs down it (+v), so y flips. The one strength knob scales the tangent
// tilt, as it scales the guess's height.
fn enh_map_normal(n: vec3<f32>, P: vec3<f32>, uv: vec2<f32>, m: vec3<f32>) -> vec3<f32> {
    let dpx = dpdx(P);
    let dpy = dpdy(P);
    let duvx = dpdx(uv);
    let duvy = dpdy(uv);
    let r1 = cross(dpy, n);
    let r2 = cross(n, dpx);
    let t = r1 * duvx.x + r2 * duvy.x;
    let b = r1 * duvx.y + r2 * duvy.y;
    let det2 = max(dot(t, t), dot(b, b));
    let strength = f32(#{ENH_BUMP_STRENGTH}) / 1000.0;
    let bumped = (t * m.x - b * m.y) * (strength * inverseSqrt(max(det2, 1e-20))) + n * m.z;
    let len2 = dot(bumped, bumped);
    // A degenerate footprint (a pixel edge-on to its surface) keeps the smooth normal.
    return select(n, bumped * inverseSqrt(max(len2, 1e-20)), len2 > 1e-20 && det2 > 1e-20);
}
#endif

@vertex
fn vertex(in: Vertex) -> TerrainVsOut {
    var out: TerrainVsOut;
    let world_from_local = mesh_functions::get_world_from_local(in.instance_index);
    out.world_position =
        mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(in.position, 1.0));
    out.clip_position = position_world_to_clip(out.world_position.xyz);
    let world_normal = mesh_functions::mesh_normal_local_to_world(in.normal, in.instance_index);
    out.uv = in.uv;
    out.uv_b = in.uv_b;
    out.color = in.color;

    // Sun specular and the diffuse sum per vertex, on the MCNR normal: clamped here, then
    // Gouraud-interpolated.
    let n = normalize(world_normal);
    out.specular = sun_sheen(out.world_position.xyz, n);
    out.primary = diffuse_sum(out.world_position.xyz, n, 1.0);
#ifdef WOW_ENH_PIXEL_LIGHT
    out.world_normal = n;
#endif
    return out;
}

@fragment
fn fragment(in: TerrainVsOut) -> @location(0) vec4<f32> {
    // The far-clip wall: the reference clips the detailed world per pixel at its far plane
    // (`farclip`, about 777 yd). Discard beyond `fog_params.w` (0 disables) on planar eye-Z.
    if (wow_light.fog_params.w > 0.0) {
        let clip_z = -(view.view_from_world * vec4<f32>(in.world_position.xyz, 1.0)).z;
        if (clip_z > wow_light.fog_params.w) {
            discard;
        }
    }

    // Per-chunk array words baked per vertex, COLOR the 4 layer words and UV1.x the alpha;
    // constant across a chunk, so they interpolate back to the integer. A word is the layer-array
    // index in its low 16 bits with the fork's flags above (adt.rs `LAYER_HAS_MAP`); with every
    // switch off the flags are 0 and the mask is the identity.
    let lw = vec4<u32>(round(in.color));
    let li = vec4<i32>(lw & vec4<u32>(0xffffu));
    let ai = i32(round(in.uv_b.x));

    let tiled = in.uv * t.params.x;
    // `.a` is the `_s` texture's sheen mask, 0 without an `_s`. `view.mip_bias` undoes the coarser
    // mip a render scale below 1 picks; the alpha and shadow arrays have one mip, so only the
    // layers take it.
    let s0 = textureSampleBias(layer_array, splat_samp, tiled, li.x, view.mip_bias);
    let s1 = textureSampleBias(layer_array, splat_samp, tiled, li.y, view.mip_bias);
    let s2 = textureSampleBias(layer_array, splat_samp, tiled, li.z, view.mip_bias);
    let s3 = textureSampleBias(layer_array, splat_samp, tiled, li.w, view.mip_bias);
    // The alpha and shadow maps (one untiled 64² grid per chunk) share the layers' repeat sampler,
    // so a linear footprint at a chunk edge would wrap to the far edge; a half-texel inset clamps.
    let auv = clamp(in.uv, vec2<f32>(0.5 / 64.0), vec2<f32>(1.0 - 0.5 / 64.0));
    let a = textureSample(alpha_array, splat_samp, auv, ai);

    var color = s0.rgb;
    color = mix(color, s1.rgb, a.r);
    color = mix(color, s2.rgb, a.g);
    color = mix(color, s3.rgb, a.b);

    // The sheen mask, blended with the colour's splat weights (the fragment program's
    // `secondary · texture[0].w`).
    var specmask = s0.a;
    specmask = mix(specmask, s1.a, a.r);
    specmask = mix(specmask, s2.a, a.g);
    specmask = mix(specmask, s3.a, a.b);

#ifdef WOW_ENH_PIXEL_LIGHT
    // Fork enhancement: both sums at the pixel, on the interpolated normal.
#ifdef WOW_ENH_BUMP
    let smooth_n = normalize(in.world_normal);
    var px_n = enh_bump(
        smooth_n,
        in.world_position.xyz,
        dot(color, vec3<f32>(0.299, 0.587, 0.114)),
    );
#ifdef WOW_ENH_NORMAL_MAP
    // The pack's generated maps, blended with the colour's splat weights. Each layer's
    // availability is its word's flag bit, blended with the same weights, so ground mixing a
    // mapped and an unmapped layer still fades between the map and the guess above; the `_n`
    // alpha is the baked roughness, not availability.
    let n0 = textureSampleBias(normal_array, splat_samp, tiled, li.x, view.mip_bias);
    let n1 = textureSampleBias(normal_array, splat_samp, tiled, li.y, view.mip_bias);
    let n2 = textureSampleBias(normal_array, splat_samp, tiled, li.z, view.mip_bias);
    let n3 = textureSampleBias(normal_array, splat_samp, tiled, li.w, view.mip_bias);
    var nm = n0;
    nm = mix(nm, n1, a.r);
    nm = mix(nm, n2, a.g);
    nm = mix(nm, n3, a.b);
    let hm = vec4<f32>((lw >> vec4<u32>(16u)) & vec4<u32>(1u));
    var avail = hm.x;
    avail = mix(avail, hm.y, a.r);
    avail = mix(avail, hm.z, a.g);
    avail = mix(avail, hm.w, a.b);
    // z rebuilds from xy: the maps are unit length, and both the four-way blend above and the
    // pack's BC7 quantisation shorten the sampled vector.
    let nm_xy = nm.rg * 2.0 - vec2<f32>(1.0);
    let mapped_n = enh_map_normal(
        smooth_n,
        in.world_position.xyz,
        tiled,
        vec3<f32>(nm_xy, sqrt(saturate(1.0 - dot(nm_xy, nm_xy)))),
    );
    px_n = normalize(mix(px_n, mapped_n, avail));
#ifdef WOW_ENH_SPECULAR
    // Fork enhancement: measured roughness drives the ground gloss in place of the authored
    // sheen mask, at the reference sheen's own amplitude (row-9 colour and exponent), so the
    // statics' strength knob does not dim it. The material map's alpha is roughness, white
    // rough, with 255 the "none baked" sentinel kept by the guess - tested a little under so
    // BC7 wobble cannot cross, as static_gx.wgsl tests it. A layer without a map falls back to
    // the statics' brightness guess; the select is per layer and blends with the splat
    // weights, so a mapped and an unmapped layer cannot seam at their border.
    let guess = smoothstep(0.15, 0.7, dot(color, vec3<f32>(0.299, 0.587, 0.114)));
    let rough = vec4<f32>(n0.a, n1.a, n2.a, n3.a);
    let measured = hm * (vec4<f32>(1.0) - step(vec4<f32>(0.992), rough));
    let g = mix(vec4<f32>(guess), vec4<f32>(1.0) - rough, measured);
    var gloss = g.x;
    gloss = mix(gloss, g.y, a.r);
    gloss = mix(gloss, g.z, a.g);
    gloss = mix(gloss, g.w, a.b);
    specmask = gloss;
#endif
#endif
#else
    let px_n = normalize(in.world_normal);
#endif
    var sun_vis = 1.0;
    // How far the shadow map replaces the baked MCSH bit, 0 at night (`enhanced_sun`).
    var map_law = 0.0;
#ifdef WOW_ENH_SUN_SHADOW
    // The sun's shadow map: it takes the sun out of the diffuse sum here and stands in for the
    // baked MCSH bit below.
    if (lights.n_directional_lights > 0u) {
        let shadow_p = vec4<f32>(in.world_position.xyz, 1.0);
        sun_vis = fetch_directional_shadow(0u, shadow_p, px_n, (view.view_from_world * shadow_p).z);
        // The shadow sun's colour carries the tuning (`enhanced_sun::aim_sun`): red the shadow
        // strength, blue the day share.
        let tune = lights.directional_lights[0].color;
        map_law = tune.b;
        sun_vis = mix(1.0, sun_vis, tune.r * tune.b);
    }
#endif
    let primary = diffuse_sum(in.world_position.xyz, px_n, sun_vis);
    let specular = sun_sheen(in.world_position.xyz, px_n);
#else
    let primary = in.primary;
    let specular = in.specular;
#endif

    // MCSH baked shadow. With `pixelShaders` and `specular` on, terrain is one pass through
    // `terrainp_s.bls`, which reads the MCSH bit from the blend texture's alpha (1 lit, 0 shadowed)
    // and uses it twice, below; with them off the reference draws a separate ambient-tint overlay.
    // Our `shadow_array` is 255 shadowed, 0 lit; a chunk with no MCSH map (`uv_b.y < 0`) is lit.
    // The sample runs unconditionally, at layer 0 for a chunk with none, and `si` selects after:
    // implicit derivatives need uniform control flow, and `si` is a varying.
    let si = in.uv_b.y;
    let mcsh = textureSample(shadow_array, splat_samp, auv, max(i32(round(si)), 0)).r;
#ifdef WOW_ENH_SUN_SHADOW
    let baked_lit = select(1.0, 1.0 - mcsh, si >= 0.0);
    let shadow_lit = mix(baked_lit, sun_vis, map_law);
#else
    let shadow_lit = select(1.0, 1.0 - mcsh, si >= 0.0);
#endif

    // The `terrainp_s.bls` combine, then an LDR clamp:
    //   diffuse  = tex · primary · (0.3·shadow + 0.7)   (a flat −30% in shadow, no tint)
    //   specular = sheen · mask · shadow                 (none in shadow)
#ifdef WOW_ENH_SUN_SHADOW
    // The flat −30% is the reference's stand-in for the sun it could not remove per pixel;
    // `diffuse_sum` has removed it, so applying both would shade twice. It returns with the
    // baked bit as the map fades out at night.
    let diffuse_term = color * primary * mix(0.3 * baked_lit + 0.7, 1.0, map_law);
#else
    let diffuse_term = color * primary * (0.3 * shadow_lit + 0.7);
#endif
    let spec_term = specular * specmask * shadow_lit;
    var tuned = clamp(diffuse_term + spec_term, vec3<f32>(0.0), vec3<f32>(1.0));

    // Gamma-space GL_LINEAR fog on planar eye-Z, as the reference computes `fogcoord`, not radial
    // distance. Per pixel matches its per-vertex fog, since a linear factor interpolates exactly.
    if (wow_light.fog_color.w > 0.5) {
        let eye_z = -(view.view_from_world * vec4<f32>(in.world_position.xyz, 1.0)).z;
        let denom = max(wow_light.fog_params.y - wow_light.fog_params.x, 0.001);
        let factor = clamp((wow_light.fog_params.y - eye_z) / denom, 0.0, 1.0);
        tuned = mix(wow_light.fog_color.xyz, tuned, factor);
    }

#ifdef WOW_ENH_SHADOW_DEBUG
    tuned = vec3<f32>(shadow_lit);
#endif
    // Raw gamma out: the framebuffer holds gamma bytes and blends in gamma like the reference's;
    // the frame's one decode is the FFXGlow combine.
    return vec4<f32>(tuned, 1.0);
}
