// The retained static-world pass: `wow_model.wgsl`'s shading for statics that never fade or
// animate (ADT doodads, WMO groups, interior M2 props), with per-vertex flag words and a per-item
// record in place of materials. `StaticGx::divert` admits opaque and alpha-tested batches with no
// env map and no depth flags. The light prefix, helpers and lighting lanes copy `wow_model.wgsl`'s
// and must stay in sync: naga_oil cannot import functions that use another module's bindings.

#import bevy_render::view::View

@group(0) @binding(0) var<uniform> view: View;

// Prefix of lighting::global_light's buffer; field order in sync with it and wow_model.wgsl.
struct WowLight {
    light_ambient: vec4<f32>,
    light_diffuse: vec4<f32>,
    light_sun: vec4<f32>,
    light_spec: vec4<f32>,
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    sh_c10_r: vec4<f32>,
    sh_c10_g: vec4<f32>,
    sh_c10_b: vec4<f32>,
    sh_c13_r: vec4<f32>,
    sh_c13_g: vec4<f32>,
    sh_c13_b: vec4<f32>,
    sh_c16: vec4<f32>,
    _water: array<vec4<f32>, 4>,
    grade: vec4<f32>,
    wmo_fog_color: vec4<f32>,
    wmo_fog_params: vec4<f32>,
    point_count: vec4<f32>,
    points: array<vec4<f32>, 512>,
    // lighting::prop_probes: 8192 slots of 7 rows; the buffer's later regions are not mirrored.
    prop_probes: array<vec4<f32>, 57344>,
}
@group(0) @binding(1) var<storage, read> wow_light: WowLight;

// Per-cell state (static_gx/render.rs `cell_layout`).
struct GxCell {
    origin: vec4<f32>, // xyz = the bake's recentring origin
}
@group(1) @binding(0) var<uniform> cell: GxCell;
// The per-item records, indexed by the vertex word's low 16 bits: x the texture-array layer, y
// the WMO batch order (0 on cells), z the MOMT SIDN colour r|g<<8|b<<16 in gamma bytes, w flags:
// bit 0 exile kill, bits 1..=13 the interior-prop probe slot, bit 14 interior fog (`[0xca7f00]`).
@group(1) @binding(1) var<storage, read> recs: array<vec4<u32>>;
@group(1) @binding(2) var tex_array: texture_2d_array<f32>;
// Repeat and clamp model-albedo samplers: trilinear, aniso 8, the same as the entity path's.
@group(1) @binding(3) var samp_repeat: sampler;
@group(1) @binding(4) var samp_clamp: sampler;
#ifdef WOW_ENH_NORMAL_MAP
// Fork enhancement (`benilla_enhanced::normal_maps`): the pack's generated normal maps, pooled
// like the albedo; items without one bind the white class and the shader drops the sample.
@group(1) @binding(5) var normal_array: texture_2d_array<f32>;
#endif

// Vertex word bits; keep in sync with static_gx/mod.rs WORD_*.
const WORD_WRAP_X: u32 = 65536u;    // 1 << 16
const WORD_WRAP_Y: u32 = 131072u;   // 1 << 17
const WORD_UNLIT: u32 = 262144u;    // 1 << 18
const WORD_FOG_OFF: u32 = 524288u;  // 1 << 19
const WORD_SHADE_LIT: u32 = 1048576u; // 1 << 20: ShadeSel::Lit, which no static carries
const WORD_TEXTURED: u32 = 2097152u;  // 1 << 21
// The WMO lane: the entity path's per-material facts as bits.
const WORD_WMO: u32 = 4194304u;        // 1 << 22: model_flags.x, a WMO surface
const WORD_INTERIOR: u32 = 8388608u;   // 1 << 23: model_flags.z, an interior group
const WORD_CLASS_INT: u32 = 16777216u; // 1 << 24: tint.w == 1, an INT batch
const WORD_CLASS_TRANS: u32 = 33554432u; // 1 << 25: tint.w == 2, a TRANS batch
const WORD_WINDOW: u32 = 67108864u;    // 1 << 26: sidn.w, the WINDOW midpoint light
const WORD_HAS_VC: u32 = 134217728u;   // 1 << 27: the batch authors vertex colours
// INTERIOR without WMO is an interior M2 prop, the entity shader's `interior_prop =
// flags.z && !flags.x`: probe lighting, interior fog, no point lights.
const WORD_MATTE: u32 = 268435456u;    // 1 << 28: ShadeSel::Matte, fixed intensity 1.0

// The alpha-test cutout reference 224/255, as wow_model.wgsl's VANILLA_ALPHA_KEY.
const VANILLA_ALPHA_KEY: f32 = 0.8784314;

#ifdef WOW_ENH_SUN_SHADOW
// Fork enhancement: the sun's shadow map, as `wow_model.wgsl` reads it. This pass has its own
// bind groups, so bevy_pbr's shadow module (bound to its mesh view layout) cannot be imported:
// the cascade pick, the biases and the filter below copy `bevy_pbr::shadows` and
// `shadow_sampling`'s Castano kernel, the default filter the entity path samples with.
#import bevy_pbr::mesh_view_types::Lights

@group(2) @binding(0) var<uniform> lights: Lights;
@group(2) @binding(1) var sun_maps: texture_depth_2d_array;
@group(2) @binding(2) var sun_maps_cmp: sampler_comparison;

// The sun's visibility at the pixel being lit, 1.0 in the vertex stage.
var<private> enh_sun_vis: f32 = 1.0;
// How far the shadow map replaces the baked shade, 0 at night (`enhanced_sun`).
var<private> enh_map_law: f32 = 0.0;

fn gx_sun_tap(uv: vec2<f32>, depth: f32, layer: i32) -> f32 {
    return textureSampleCompareLevel(sun_maps, sun_maps_cmp, uv, layer, depth);
}

fn gx_sun_filter(light_local: vec2<f32>, depth: f32, layer: i32) -> f32 {
    let size = vec2<f32>(textureDimensions(sun_maps));
    let inv = 1.0 / size;
    let uv = light_local * size;
    var base_uv = floor(uv + 0.5);
    let s = uv.x + 0.5 - base_uv.x;
    let t = uv.y + 0.5 - base_uv.y;
    base_uv = (base_uv - 0.5) * inv;
    let uw = vec3<f32>(4.0 - 3.0 * s, 7.0, 1.0 + 3.0 * s);
    let u = vec3<f32>((3.0 - 2.0 * s) / uw.x - 2.0, (3.0 + s) / uw.y, s / uw.z + 2.0);
    let vw = vec3<f32>(4.0 - 3.0 * t, 7.0, 1.0 + 3.0 * t);
    let v = vec3<f32>((3.0 - 2.0 * t) / vw.x - 2.0, (3.0 + t) / vw.y, t / vw.z + 2.0);
    var sum = 0.0;
    for (var j = 0; j < 3; j = j + 1) {
        for (var i = 0; i < 3; i = i + 1) {
            sum += uw[i] * vw[j] * gx_sun_tap(base_uv + vec2<f32>(u[i], v[j]) * inv, depth, layer);
        }
    }
    return sum / 144.0;
}

fn gx_sun_cascade(ci: u32, P: vec3<f32>, n: vec3<f32>) -> f32 {
    let light = &lights.directional_lights[0];
    let cascade = &(*light).cascades[ci];
    let offset = (*light).shadow_normal_bias * (*cascade).texel_size * n
        + (*light).shadow_depth_bias * (*light).direction_to_light;
    let clip = (*cascade).clip_from_world * vec4<f32>(P + offset, 1.0);
    if (clip.w <= 0.0) {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    if (any(ndc.xy < vec2<f32>(-1.0)) || ndc.z < 0.0 || any(ndc > vec3<f32>(1.0))) {
        return 1.0;
    }
    let local = ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return gx_sun_filter(local, ndc.z, i32((*light).depth_texture_base_index + ci));
}

// Sets `enh_sun_vis` and `enh_map_law` for the pixel at P.
fn gx_sun_fetch(P: vec3<f32>, n: vec3<f32>) {
    if (lights.n_directional_lights == 0u) {
        return;
    }
    let light = &lights.directional_lights[0];
    // The shadow sun's colour carries the tuning (`enhanced_sun::aim_sun`): red the shadow
    // strength, blue the day share. Past the last cascade the pixel is lit, on the map's law.
    let tune = (*light).color;
    enh_map_law = tune.b;
    let depth = -(view.view_from_world * vec4<f32>(P, 1.0)).z;
    let count = (*light).num_cascades;
    var ci = count;
    for (var i = 0u; i < count; i = i + 1u) {
        if (depth < (*light).cascades[i].far_bound) {
            ci = i;
            break;
        }
    }
    if (ci >= count) {
        return;
    }
    var vis = gx_sun_cascade(ci, P, n);
    if (ci + 1u < count) {
        let far = (*light).cascades[ci].far_bound;
        let next_near = (1.0 - (*light).cascades_overlap_proportion) * far;
        if (depth >= next_near) {
            vis = mix(vis, gx_sun_cascade(ci + 1u, P, n), (depth - next_near) / (far - next_near));
        }
    }
    enh_sun_vis = mix(1.0, vis, tune.r * tune.b);
}
#endif

// ---- mirrored law (wow_model.wgsl) ----

fn wow_normalize(v: vec3<f32>) -> vec3<f32> {
    let l2 = dot(v, v);
    return select(vec3<f32>(0.0), normalize(v), l2 > 1e-12);
}

fn point_light_sum(P: vec3<f32>, N: vec3<f32>, anchor: vec3<f32>) -> vec4<f32> {
    let count = u32(wow_light.point_count.x);
    var sel = array<u32, 3>(0u, 0u, 0u);
    var sd = array<f32, 3>(1e30, 1e30, 1e30);
    for (var i = 0u; i < count; i = i + 1u) {
        let pos_range = wow_light.points[2u * i];
        let dv = pos_range.xyz - anchor;
        let d2 = dot(dv, dv);
        if (d2 > pos_range.w * pos_range.w) {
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
    var sum = vec4<f32>(0.0);
    for (var s = 0u; s < 3u; s = s + 1u) {
        if (sd[s] > 9.9e29) {
            break;
        }
        let pos_range = wow_light.points[2u * sel[s]];
        let to_light = pos_range.xyz - P;
        let d = length(to_light);
        let atten = 1.0 / (0.7 * d + 0.03 * d * d);
        let nl = max(dot(N, to_light / max(d, 1e-4)), 0.0);
        sum += vec4<f32>(wow_light.points[2u * sel[s] + 1u].rgb * (atten * nl), 1.0);
    }
    return sum;
}

// The lit colour at one vertex, `wow_model.wgsl`'s `vertex_light` over the flag words: the
// reference lights per vertex and interpolates the clamped colour, the vertex colour inside the
// clamp as the lit material. Both faces light from the submitted normal (no
// GL_LIGHT_MODEL_TWO_SIDE in the reference). `vc` is the vertex colour, white where the batch
// authors none; `point_lit.w` counts the bound point lights.
fn vertex_light(normal: vec3<f32>, point_lit: vec4<f32>, vc: vec4<f32>, word: u32) -> vec3<f32> {
    let n_lit = wow_normalize(normal);
#ifndef WOW_ENH_SUN_SHADOW
    let L = -normalize(wow_light.light_sun.xyz);
#else
    // Fork enhancement: a shadowed pixel loses the sun's N·L.
    let L = -normalize(wow_light.light_sun.xyz) * enh_sun_vis;
#endif
    let ndotl = max(dot(n_lit, L), 0.0);
    // The FFP light sum, unclamped: GL clamps the lit colour once, after the material colour.
    let sum_nl = wow_light.light_ambient.rgb + wow_light.light_diffuse.rgb * ndotl;
    let rec = recs[word & 0xffffu];
    if ((word & WORD_WMO) != 0u) {
        // ---- WMO surfaces: wow_model.wgsl's is_wmo lane ----
        // Interior batch classes: INT is unlit (the bake is the room's light), TRANS's lit pass
        // and EXT take the FFP sum. Exterior groups take it at sun scale 1, no terrain shade and
        // no SH lobe (prog 198/VS 151). WINDOW (MOMT 0x20), interior drawer only: GL_LIGHT0
        // becomes the Direct/Ambient midpoint as diffuse and it +16/255 as ambient, that byte
        // add saturating on its own (0x6d37e0).
        let window_mid = 0.5 * (wow_light.light_ambient.rgb + wow_light.light_diffuse.rgb);
        let sum_window = min(window_mid + vec3<f32>(16.0 / 255.0), vec3<f32>(1.0))
            + window_mid * ndotl;
        var sum_wmo = sum_nl;
        // SIDN night glow (MOMT 0x10): authored emissive × night fraction, an emission term
        // inside the clamp and never MOCV-multiplied; zero on INT, and TRANS's blend weights it.
        var sidn_w = 1.0;
        if ((word & WORD_INTERIOR) != 0u) {
            sum_wmo = select(sum_nl, sum_window, (word & WORD_WINDOW) != 0u);
            if ((word & WORD_CLASS_INT) != 0u) {
                sum_wmo = vec3<f32>(1.0);
                sidn_w = 0.0;
            }
        }
        let sidn_rgb = vec3<f32>(
            f32(rec.z & 0xffu),
            f32((rec.z >> 8u) & 0xffu),
            f32((rec.z >> 16u) & 0xffu),
        ) / 255.0;
        let sidn_e = sidn_rgb * (wow_light.grade.x * sidn_w);
        // GL_COLOR_MATERIAL: MOCV multiplies the light sum inside the clamp; emission adds beside.
        return clamp(vc.rgb * sum_wmo + sidn_e, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    // Order-2 SH basis terms of the vertex normal, for the doodad lobe and the probe lane.
    let quad = vec4<f32>(n_lit.x * n_lit.y, n_lit.y * n_lit.z, n_lit.z * n_lit.z, n_lit.x * n_lit.z);
    let x2y2 = n_lit.x * n_lit.x - n_lit.y * n_lit.y;
    var e: vec3<f32>;
    if ((word & WORD_INTERIOR) != 0u) {
        // ---- interior M2 props: wow_model.wgsl's interior-prop lane ----
        // The spawn-folded SH probe (MODD ambient, fixed-axis diffuse, the group's MOLR lobes)
        // over the vertex normal; its soft wrap is the reference's, not a hard max(N·L, 0).
        let probe = 7u * ((rec.w >> 1u) & 0x1fffu);
        let n1 = vec4<f32>(n_lit, 1.0);
        e = vec3<f32>(
            dot(wow_light.prop_probes[probe + 0u], n1)
                + dot(wow_light.prop_probes[probe + 3u], quad)
                + wow_light.prop_probes[probe + 6u].x * x2y2,
            dot(wow_light.prop_probes[probe + 1u], n1)
                + dot(wow_light.prop_probes[probe + 4u], quad)
                + wow_light.prop_probes[probe + 6u].y * x2y2,
            dot(wow_light.prop_probes[probe + 2u], n1)
                + dot(wow_light.prop_probes[probe + 5u], quad)
                + wow_light.prop_probes[probe + 6u].z * x2y2,
        );
    } else {
        // ---- exterior ADT doodads and exterior MODD props ----
        // Model2.bls order-2 SH sun lobe at intensity 0.5 Shaded (MCSH), 1.0 Matte, 2.5 Lit,
        // baked unclamped as wow_model.wgsl's (`0x71c4e0`); only the per-vertex sum clamps.
#ifndef WOW_ENH_SUN_SHADOW
        let shade_t = select(1.0, 0.0, (word & WORD_SHADE_LIT) != 0u);
        let intensity = select(mix(2.5, 0.5, shade_t), 1.0, (word & WORD_MATTE) != 0u);
#else
        // Fork enhancement: the shadow map is the shade, 1.0 lit and 0.5 shadowed as
        // `wow_model.wgsl` takes a doodad; at night the baked shade comes back.
        let baked_t = select(1.0, 0.0, (word & WORD_SHADE_LIT) != 0u);
        let baked_i = select(mix(2.5, 0.5, baked_t), 1.0, (word & WORD_MATTE) != 0u);
        let intensity = mix(baked_i, mix(0.5, 1.0, enh_sun_vis), enh_map_law);
#endif
        let sun_dc = wow_light.grade.yzw * intensity;
        let sun_lobe = vec3<f32>(
            wow_light.sh_c10_r.w + sun_dc.x
                + intensity
                    * (dot(wow_light.sh_c10_r.xyz, n_lit) + dot(wow_light.sh_c13_r, quad)
                        + wow_light.sh_c16.x * x2y2),
            wow_light.sh_c10_g.w + sun_dc.y
                + intensity
                    * (dot(wow_light.sh_c10_g.xyz, n_lit) + dot(wow_light.sh_c13_g, quad)
                        + wow_light.sh_c16.y * x2y2),
            wow_light.sh_c10_b.w + sun_dc.z
                + intensity
                    * (dot(wow_light.sh_c10_b.xyz, n_lit) + dot(wow_light.sh_c13_b, quad)
                        + wow_light.sh_c16.z * x2y2),
        );
        // Sun disabled (light_sun.w) falls back to the FFP sum, like the entity path.
        e = select(sum_nl, sun_lobe, wow_light.light_sun.w > 0.5);
    }
    // `Model2.bls`: with a point light bound the program clamps E to [0, 1] before `c28`
    // multiplies it, with none it writes `c28·E` to the saturating `oD0`.
    e += point_lit.rgb;
    if (point_lit.w > 0.5) {
        e = clamp(e, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    // `c28`: the vertex colour, the M2Color baked constant, is the lit material.
    return clamp(vc.rgb * e, vec3<f32>(0.0), vec3<f32>(1.0));
}

// ---- the pass ----

struct GxVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) word: u32,
    @location(4) anchor: vec3<f32>,
    // MOCV or the baked constant tint; white where the batch authors none (WORD_HAS_VC).
    @location(5) color: vec4<f32>,
}

struct GxVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) word: u32,
    // The lit colour from `vertex_light`, clamped at the vertex and interpolated.
    @location(4) primary: vec3<f32>,
    @location(5) color: vec4<f32>,
#ifdef WOW_ENH_PIXEL_LIGHT
    // Fork enhancement: the light law's inputs, for the per-pixel light.
    @location(1) normal: vec3<f32>,
    @location(6) @interpolate(flat) anchor: vec3<f32>,
#endif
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

#ifdef WOW_ENH_BUMP
#ifdef WOW_ENH_NORMAL_MAP
// Fork enhancement (`docs/ENHANCED_ASSETS.md`): the pack's generated tangent-space map `m`,
// applied on the same tangent-free path as `enh_bump`; copies terrain.wgsl's, as the light
// prefix above copies wow_model.wgsl's. The frame comes from screen-space derivatives of the
// position and the sampling UV (Schüler, "Normal Mapping Without Precomputed Tangents"). The
// generator writes green up the image while the derived bitangent runs down it (+v), so y flips.
// The one strength knob scales the tangent tilt, as it scales the guess's height.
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
#endif

#ifdef WOW_ENH_SPECULAR
// Fork enhancement (`benilla_enhanced::specular`): the sun's highlight at P on the tilted normal
// `n`. The reference gives one to the ground alone; this is that law (`terrain.wgsl`'s
// `sun_sheen`: row-9 colour, exponent `light_spec.w`, local viewer) on the static world. A
// shadowed pixel takes none, nor a face turned from the sun, and it fades out at night with the
// shadow map, since the reference's lighting sun never sets.
fn enh_specular(P: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let l = -normalize(wow_light.light_sun.xyz);
    let v = normalize(view.world_position - P);
    let ndoth = max(dot(n, normalize(l + v)), 0.0);
    var reach = step(0.0, dot(n, l));
#ifdef WOW_ENH_SUN_SHADOW
    reach *= enh_sun_vis * enh_map_law;
#endif
    return wow_light.light_spec.rgb * (pow(ndoth, wow_light.light_spec.w) * reach);
}
#endif

#ifdef WOW_ENH_PIXEL_LIGHT
// Fork enhancement: the vertex stage's light law at one pixel, on the normal `n`.
fn enh_pixel_primary(vs: GxVsOut, n: vec3<f32>) -> vec3<f32> {
#ifdef WOW_ENH_SUN_SHADOW
    // Outdoors only: an interior takes no sun.
    if ((vs.word & WORD_INTERIOR) == 0u) {
        gx_sun_fetch(vs.world_position.xyz, n);
    }
#endif
    var lit = vec4<f32>(0.0);
    if ((vs.word & (WORD_WMO | WORD_INTERIOR)) == 0u) {
        lit = point_light_sum(vs.world_position.xyz, n, vs.anchor);
    }
    let vc = select(vec4<f32>(1.0), vs.color, (vs.word & WORD_HAS_VC) != 0u);
    return vertex_light(n, lit, vc, vs.word);
}
#endif

@vertex
fn vertex(v: GxVertex) -> GxVsOut {
    var out: GxVsOut;
    // Exile kill bit (record w bit 0): every vertex of the item collapses to one point, so its
    // triangles are zero-area and rasterize nothing; triangles never span items.
    if ((recs[v.word & 0xffffu].w & 1u) != 0u) {
        out.position = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.world_position = vec4<f32>(0.0);
        out.uv = vec2<f32>(0.0);
        out.word = v.word;
        out.primary = vec3<f32>(0.0);
        out.color = vec4<f32>(1.0);
#ifdef WOW_ENH_PIXEL_LIGHT
        out.normal = vec3<f32>(0.0);
        out.anchor = vec3<f32>(0.0);
#endif
        return out;
    }
    // Camera-relative for f32 precision: the recentred vertex plus (cell origin - camera).
    let p_cam = v.position + (cell.origin.xyz - view.world_position);
    let world = v.position + cell.origin.xyz;
    out.world_position = vec4<f32>(world, 1.0);
    let view_rot = mat3x3<f32>(
        view.view_from_world[0].xyz,
        view.view_from_world[1].xyz,
        view.view_from_world[2].xyz,
    );
    out.position = view.clip_from_view * vec4<f32>(view_rot * p_cam, 1.0);
    // Authored MOBA batch order (record y, 0 on cells): a later coplanar batch wins reverse-Z
    // GreaterEqual in any draw order, because the draw sort does not keep authored order.
    out.position.z *= 1.0 + f32(recs[v.word & 0xffffu].y) * 1.1920929e-7;
    out.uv = v.uv;
    out.word = v.word;
    out.color = v.color;
    // Up to 3 nearest point lights, chosen from the placement origin. WMO surfaces take none,
    // as in the reference; interior props neither: the probe holds their group's MOLR lights.
    var point_lit = vec4<f32>(0.0);
    if ((v.word & (WORD_WMO | WORD_INTERIOR)) == 0u) {
        point_lit = point_light_sum(world, v.normal, v.anchor);
    }
    // A colour-less batch takes a constant 1.0 (WORD_HAS_VC).
    let vc = select(vec4<f32>(1.0), v.color, (v.word & WORD_HAS_VC) != 0u);
    out.primary = vertex_light(v.normal, point_lit, vc, v.word);
#ifdef WOW_ENH_PIXEL_LIGHT
    out.normal = v.normal;
    out.anchor = v.anchor;
#endif
    return out;
}

@fragment
#ifdef WOW_ENH_PIXEL_LIGHT
fn fragment(vs_in: GxVsOut) -> @location(0) vec4<f32>
#else
fn fragment(in: GxVsOut) -> @location(0) vec4<f32>
#endif
{
#ifdef WOW_ENH_PIXEL_LIGHT
    // Fork enhancement: `primary` is relit here; everything below reads it as the reference does.
    var in = vs_in;
#ifndef WOW_ENH_BUMP
    in.primary = enh_pixel_primary(vs_in, wow_normalize(vs_in.normal));
#endif
#endif
    // The hard farclip wall: per-pixel planar eye-Z, the same plane as the entity path.
    let eye_z = -(view.view_from_world * vec4<f32>(in.world_position.xyz, 1.0)).z;
    if (wow_light.fog_params.w > 0.0 && eye_z > wow_light.fog_params.w) {
        discard;
    }
    // The sampler follows the wrap flags; a mixed batch clamps its clamped axis a half texel in.
    // Every sample runs unconditionally, then `textured` selects: implicit derivatives need
    // uniform control flow, and `word` is a per-primitive fragment input. An untextured item
    // samples layer 0, whose result the select drops.
    let textured = (in.word & WORD_TEXTURED) != 0u;
    let wrap_x = (in.word & WORD_WRAP_X) != 0u;
    let wrap_y = (in.word & WORD_WRAP_Y) != 0u;
#ifdef WOW_ENH_NORMAL_MAP
    // Record x packs the normal-map layer into its high bits; the albedo layer is the low 16.
    let layer = select(0, i32(recs[in.word & 0xffffu].x & 0xffffu), textured);
#else
    let layer = select(0, i32(recs[in.word & 0xffffu].x), textured);
#endif
    let dims = vec2<f32>(textureDimensions(tex_array).xy);
    let inset = 0.5 / dims;
    var uv_mixed = in.uv;
    if (!wrap_x) {
        uv_mixed.x = clamp(uv_mixed.x, inset.x, 1.0 - inset.x);
    }
    if (!wrap_y) {
        uv_mixed.y = clamp(uv_mixed.y, inset.y, 1.0 - inset.y);
    }
    // The render-scale LOD bias: bevy's material path applies it for free, this lane by hand.
    let c_repeat = textureSampleBias(tex_array, samp_repeat, in.uv, layer, view.mip_bias);
    let c_clamp = textureSampleBias(tex_array, samp_clamp, in.uv, layer, view.mip_bias);
    let c_mixed = textureSampleBias(tex_array, samp_repeat, uv_mixed, layer, view.mip_bias);
    var base = vec4<f32>(1.0);
    if (textured) {
        if (wrap_x && wrap_y) {
            base = c_repeat;
        } else if (!wrap_x && !wrap_y) {
            base = c_clamp;
        } else {
            base = c_mixed;
        }
    }
#ifdef WOW_ENH_BUMP
    // Fork enhancement: the relight waits for the texel, whose brightness tilts the normal.
    let smooth_n = wow_normalize(vs_in.normal);
    var px_n = enh_bump(
        smooth_n,
        vs_in.world_position.xyz,
        dot(base.rgb, vec3<f32>(0.299, 0.587, 0.114)),
    );
#ifdef WOW_ENH_NORMAL_MAP
    // The pack's generated map replaces the guess on an item that has one (record x bit 31). The
    // sample runs unconditionally for uniform control flow; `uv_mixed` stands in for the albedo's
    // exact sampler choice, which a normal map does not need to half-texel precision.
    let nrec = recs[in.word & 0xffffu].x;
    let nm = textureSampleBias(
        normal_array,
        samp_repeat,
        uv_mixed,
        i32((nrec >> 16u) & 0x7fffu),
        view.mip_bias,
    );
    // z rebuilds from xy: the maps are unit length, and the pack's BC7 quantisation shortens the
    // sampled vector.
    let nm_xy = nm.rg * 2.0 - vec2<f32>(1.0);
    let mapped_n = enh_map_normal(
        smooth_n,
        vs_in.world_position.xyz,
        uv_mixed,
        vec3<f32>(nm_xy, sqrt(saturate(1.0 - dot(nm_xy, nm_xy)))),
    );
    if ((nrec & 0x80000000u) != 0u) {
        px_n = mapped_n;
    }
#endif
    in.primary = enh_pixel_primary(vs_in, px_n);
#endif
    var coverage = 1.0;
#ifdef GX_CUTOUT
#ifdef WOW_ENH_A2C
    // Fork enhancement: the alpha test's edge, one pixel wide, as the multisample coverage.
    coverage = clamp((base.a - VANILLA_ALPHA_KEY) / max(fwidth(base.a), 1e-4) + 0.5, 0.0, 1.0);
#else
    if (base.a < VANILLA_ALPHA_KEY) {
        discard;
    }
#endif
#endif
    // A colour-less batch takes a constant 1.0, not interpolated white: interpolating a constant
    // attribute gives 1.0±ε, and base × 0.99999994 rounds about half the pixels one byte down.
    let has_vc = (in.word & WORD_HAS_VC) != 0u;
    let vc = select(vec4<f32>(1.0), in.color, has_vc);
    let folded = select(base.rgb, base.rgb * vc.rgb, has_vc);
    // The stage-0 modulate: the texel times the lit colour `vertex_light` clamped per vertex,
    // whose vertex colour is inside its clamp.
    var rgb = base.rgb * in.primary;
    if ((in.word & WORD_WMO) != 0u && (in.word & WORD_INTERIOR) != 0u) {
        if ((in.word & WORD_CLASS_TRANS) != 0u) {
            // TRANS: the lit pass by MOCV.a (blend 9) under the unlit `tex × MOCV` by 1 − MOCV.a
            // (blend 7), `0x6b5190`, as one lerp.
            rgb = base.rgb * mix(vc.rgb, in.primary, vc.a);
        } else if ((in.word & WORD_CLASS_INT) != 0u && has_vc) {
            // INT self-illumination, the reference's interior pixel shader (literal 4.0):
            // tex·MOCV·(1 + 4·MOCV.a), clamped once. A colour-less INT batch keeps tex × lit.
            rgb = clamp(
                base.rgb * vc.rgb * (1.0 + 4.0 * vc.a),
                vec3<f32>(0.0),
                vec3<f32>(1.0),
            );
        }
    }
    // Unlit (M2 UNLIT 0x01, WMO UNLIT on an exterior group): texture × vertex colour, no light.
    if ((in.word & WORD_UNLIT) != 0u) {
        rgb = folded;
    }
#ifdef WOW_ENH_SPECULAR
    // Fork enhancement: the sun's highlight, outdoors and on lit batches only. Without a measured
    // roughness a brighter texel stands for a smoother surface, so dark mortar and bark furrows
    // stay matt. The strength arrives in thousandths, since a shader def carries no float.
    if ((in.word & (WORD_INTERIOR | WORD_UNLIT)) == 0u) {
        var gloss = smoothstep(0.15, 0.7, dot(base.rgb, vec3<f32>(0.299, 0.587, 0.114)));
#ifdef WOW_ENH_NORMAL_MAP
        // The bake rides generated roughness (white rough) in the material map's alpha
        // (`roughness.py`). Alpha 255 means none was baked - a pack from before the roughness
        // step, or a tileset, whose alpha the terrain path reads as availability - and keeps
        // the guess; the test sits a little under it so BC7 wobble cannot cross over.
        if ((nrec & 0x80000000u) != 0u && nm.a < 0.992) {
            gloss = 1.0 - nm.a;
        }
#endif
        let amount = gloss * f32(#{ENH_SPECULAR_STRENGTH}) / 1000.0;
        rgb = min(rgb + enh_specular(vs_in.world_position.xyz, px_n) * amount, vec3<f32>(1.0));
    }
#endif
    // Planar eye-Z fog; other fog modes belong to blends never admitted here. The interior triple
    // keys on the per-frame record bit, not `WORD_INTERIOR`: the client sets it per group under
    // `[0xca7f00]` (`0x6b5190` for surfaces, `0x6b62e0` for the group's doodads).
    var fog_color = wow_light.fog_color;
    var fog_span = wow_light.fog_params.xy;
    if ((recs[in.word & 0xffffu].w & 16384u) != 0u) {
        fog_color = wow_light.wmo_fog_color;
        fog_span = wow_light.wmo_fog_params.xy;
    }
    if (fog_color.w > 0.5 && (in.word & WORD_FOG_OFF) == 0u) {
        let denom = max(fog_span.y - fog_span.x, 0.001);
        let factor = clamp((fog_span.y - eye_z) / denom, 0.0, 1.0);
        rgb = mix(fog_color.xyz, rgb, factor);
    }
    // Gamma-space output; every draw here is opaque, so alpha is 1.0 or the cutout's coverage.
    return vec4<f32>(rgb, coverage);
}

// ---- Fork enhancement: the sun's shadow pass ----
//
// Depth only, into one cascade of the shadow map; `view` is that cascade's. An opaque pipeline
// binds no fragment stage, a cutout one tests alpha as the pass above does.

struct GxCasterOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) word: u32,
}

@vertex
fn caster_vertex(v: GxVertex) -> GxCasterOut {
    var out: GxCasterOut;
    out.uv = v.uv;
    out.word = v.word;
    // The exile kill bit, as above: an exiled item casts from its entity.
    if ((recs[v.word & 0xffffu].w & 1u) != 0u) {
        out.position = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    out.position = view.clip_from_world * vec4<f32>(v.position + cell.origin.xyz, 1.0);
#ifdef GX_CLAMP_DEPTH
    // No depth-clip control on this device: a caster in front of the cascade's near plane is
    // pressed onto it, where the rasterizer would clip it away.
    out.position.z = min(out.position.z, out.position.w);
#endif
    return out;
}

@fragment
fn caster_fragment(in: GxCasterOut) {
    let textured = (in.word & WORD_TEXTURED) != 0u;
#ifdef WOW_ENH_NORMAL_MAP
    // Record x packs the normal-map layer into its high bits; the albedo layer is the low 16.
    let layer = select(0, i32(recs[in.word & 0xffffu].x & 0xffffu), textured);
#else
    let layer = select(0, i32(recs[in.word & 0xffffu].x), textured);
#endif
    // One sampler serves: a card's alpha edge does not sit on its wrap seam. Mipped like the
    // entity path's caster, so a placement casts the same on either path.
    let alpha = textureSample(tex_array, samp_repeat, in.uv, layer).a;
    if (textured && alpha < VANILLA_ALPHA_KEY) {
        discard;
    }
}
