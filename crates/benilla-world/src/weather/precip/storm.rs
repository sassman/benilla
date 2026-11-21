//! The enhanced sand storm (`WOW_ENH_SANDSTORM`, `benilla_enhanced::sandstorm`): one coherent
//! wind field streaming thousands of velocity-stretched grains through a camera-local volume,
//! in place of the reference's independent grain pool (`spawn_grain`), whose grains each live
//! and die alone with no shared flow. The sand mist and its laws are untouched: the enhancement
//! is the grain motion, not the murk.
//!
//! The motion model, ported from the judged mockup:
//! - one base storm wind, strong horizontal with a slight sink, on the mist's own heading frame
//!   so grains and murk stream the same way;
//! - curl-noise eddies evaluated in a frame advected with the flow, so they travel downwind
//!   instead of boiling in place; the curl of a scalar field is divergence-free, so grains swirl
//!   without bunching into clumps;
//! - a slow gust wave multiplying wind speed and grain visibility, so density surges in waves;
//! - grains stretched along their velocity, recycled through a wrapping camera-local box, fading
//!   with distance for depth layering, tinted by the zone's storm fog colour exactly as the
//!   reference grains are.

use avian3d::prelude::{SpatialQuery, SpatialQueryFilter};
use bevy::math::{Quat, Vec3};

use crate::particles::buffer::EffectVertex;

use super::pool::HeightCache;
use super::render::FlakeView;
use super::{rand01, wow_azimuth_to_bevy, WeatherKind, WeatherState, WeatherWind};

/// The storm wind's planar speed, yd/s: a shade above the reference grain stream's ~18.7, so the
/// flow reads as a storm rather than the pool's drift.
const STORM_SPEED: f32 = 22.0;
/// A slight sink, yd/s: storm sand is carried, not falling; the reference's grains even climb.
const STORM_SINK: f32 = 2.0;
/// The eddy field's wavelength in yards and its swirl gain in yd/s per unit of scalar slope.
const EDDY_WAVELENGTH: f32 = 14.0;
const EDDY_SPEED: f32 = 2.5;
/// Vertical bob amplitude, yd/s: a separate noise channel, small enough that its divergence
/// cannot visibly pool grains.
const BOB_SPEED: f32 = 1.4;
/// The gust wave's base period in seconds and the swing it puts on the wind speed.
const GUST_PERIOD_S: f32 = 5.0;
const GUST_SPEED_SWING: f32 = 0.35;
/// Grain visibility under the gust wave: a lull dims to this floor, a surge shows everything.
const GUST_ALPHA_FLOOR: f32 = 0.55;
/// The grain budget at density scale 1 (`WOW_ENH_SANDSTORM_DENSITY`), times the weather ramp.
const STORM_GRAINS: usize = 3000;
/// The wrapping camera-local volume: horizontal half-extent, vertical half-extent and its lift
/// above the eye (so the box spans eye−10..eye+14 — sand lives low).
const VOL_HALF_XY: f32 = 40.0;
const VOL_HALF_Y: f32 = 12.0;
const VOL_LIFT: f32 = 2.0;
/// The streak: seconds of motion each half-quad spans, clamped in yards, and the width in era
/// pixels of an 800-px-tall screen (`FlakeView::world_per_px`), the sand grains' own size frame.
const STRETCH_S: f32 = 0.045;
const STRETCH_MIN: f32 = 0.12;
const STRETCH_MAX: f32 = 1.3;
const STORM_PX: f32 = 2.2;
/// The distance fade's end; at most [`VOL_HALF_XY`], so a wrap at the downwind face is invisible.
const FADE_FAR: f32 = 40.0;
/// The streak-length boost for near grains: `clamp(1.5 − d/25, 0.7, 1.5)`'s knee distance.
const NEAR_LEN_KNEE: f32 = 25.0;
/// Fade-in after a birth, wrap or ground death, so recycling never pops.
const REFADE_S: f32 = 0.3;
/// Per-grain half-spans: share of the storm wind and of the streak size.
const SPEED_JITTER: f32 = 0.2;
const SIZE_JITTER: f32 = 0.3;
/// A grain this close above its cell's ground is dead against it: the sim-side stand-in for a
/// soft-particle depth fade, which the effect stream's shader has no depth tap for.
const GROUND_SKIM: f32 = 0.2;
/// Ease time constants: the heading trails the mist yaw (which snaps with the player's facing),
/// and the density drains a wire cut over about a second instead of popping the whole field.
const HEADING_TAU_S: f32 = 2.0;
const DENSITY_TAU_S: f32 = 0.8;

/// Noise channels, so the eddy, bob and gust fields decorrelate on one hash.
const SEED_EDDY: u32 = 0x9d2c_5680;
const SEED_EDDY2: u32 = 0x3c6e_f372;
const SEED_BOB: u32 = 0xb529_7a4d;
const SEED_GUST: u32 = 0x6c07_8965;
const SEED_GUST2: u32 = 0x1f83_d9ab;

/// One streamed grain.
pub(super) struct Grain {
    pub(super) pos: Vec3,
    /// This frame's velocity, written by the advance; the draw stretches along it.
    pub(super) vel: Vec3,
    /// Ground height (Bevy y) of the grain's cell, re-sampled on each new cell like the
    /// reference drops', so grains die against roofs and rising ground.
    land_y: f32,
    cell: (i32, i32),
    /// Seconds since (re)birth: the re-fade ramp.
    pub(super) age: f32,
    /// Share of the storm wind, 1 ± [`SPEED_JITTER`].
    speed: f32,
    /// Streak width and length scale, 1 ± [`SIZE_JITTER`].
    pub(super) size: f32,
}

/// The storm field: its grains, its own RNG (the shared precip stream stays untouched, so rain
/// and snow spawn identically with the switch on), and the advected frames.
pub(super) struct Storm {
    pub(super) grains: Vec<Grain>,
    rng: u32,
    /// How far the wind has carried the eddy frame: noise is sampled at `pos − drift`, which is
    /// what makes the eddies travel downwind instead of boiling in place.
    drift: Vec3,
    /// Eased storm heading (WoW frame), trailing [`WeatherWind::heading_wow`].
    heading: f32,
    /// Eased sand density, 0..1.
    density: f32,
    /// The gust clock, seconds.
    t: f32,
    /// This frame's gust visibility, [`GUST_ALPHA_FLOOR`]..1, read by the draw.
    pub(super) vis: f32,
}

impl Default for Storm {
    fn default() -> Self {
        Self {
            grains: Vec::new(),
            rng: 0x2545_f491,
            drift: Vec3::ZERO,
            heading: 0.0,
            density: 0.0,
            t: 0.0,
            vis: 1.0,
        }
    }
}

impl Storm {
    /// The 1 Hz state-log line while the field is live.
    pub(super) fn census(&self) -> Option<String> {
        (!self.grains.is_empty()).then(|| {
            format!(
                "{} grains, gust {:.2}, heading {:.2}",
                self.grains.len(),
                self.vis,
                self.heading
            )
        })
    }
}

/// Lattice hash to [−1, 1); one integer hash rather than a gradient table, because value noise
/// only needs decorrelated corners.
fn lattice(ix: i32, iz: i32, seed: u32) -> f32 {
    let mut h = (ix as u32)
        .wrapping_mul(0x8da6_b343)
        .wrapping_add((iz as u32).wrapping_mul(0xd816_3841))
        .wrapping_add(seed.wrapping_mul(0xcb1a_b31f));
    h ^= h >> 13;
    h = h.wrapping_mul(0x9e37_79b1);
    h ^= h >> 16;
    (h & 0x00ff_ffff) as f32 / 0x0080_0000u32 as f32 - 1.0
}

/// Smoothstep and its derivative: C1 across lattice cells, so the curl field has no seams.
fn fade(t: f32) -> (f32, f32) {
    (t * t * (3.0 - 2.0 * t), 6.0 * t * (1.0 - t))
}

/// Value noise on the unit lattice with its analytic gradient, so the curl costs no extra taps.
fn noise2(x: f32, z: f32, seed: u32) -> (f32, f32, f32) {
    let (bx, bz) = (x.floor(), z.floor());
    let (fx, fz) = (x - bx, z - bz);
    let (ix, iz) = (bx as i32, bz as i32);
    let a = lattice(ix, iz, seed);
    let b = lattice(ix + 1, iz, seed);
    let c = lattice(ix, iz + 1, seed);
    let d = lattice(ix + 1, iz + 1, seed);
    let (u, du) = fade(fx);
    let (v, dv) = fade(fz);
    let k = a - b - c + d;
    (
        a + (b - a) * u + (c - a) * v + k * u * v,
        du * ((b - a) + k * v),
        dv * ((c - a) + k * u),
    )
}

/// 1-D value noise in [−1, 1], for the gust wave.
fn noise1(t: f32, seed: u32) -> f32 {
    let b = t.floor();
    let (u, _) = fade(t - b);
    let a = lattice(b as i32, 0, seed);
    let c = lattice(b as i32 + 1, 0, seed);
    a + (c - a) * u
}

/// The gust wave, 0..1: two octaves over [`GUST_PERIOD_S`], so surges arrive every few seconds
/// with faster flutter on top.
fn gust01(t: f32) -> f32 {
    let n =
        noise1(t / GUST_PERIOD_S, SEED_GUST) + 0.5 * noise1(t * 2.0 / GUST_PERIOD_S, SEED_GUST2);
    (n / 1.5).mul_add(0.5, 0.5).clamp(0.0, 1.0)
}

/// The eddy velocity at a world point: the 2-D curl `(∂ψ/∂z, 0, −∂ψ/∂x)` of a two-octave scalar
/// value-noise `ψ` sampled in the drift frame, plus the bob channel's vertical. Divergence-free
/// in the plane by construction.
fn eddy(p: Vec3, drift: Vec3) -> Vec3 {
    let x = (p.x - drift.x) / EDDY_WAVELENGTH;
    let z = (p.z - drift.z) / EDDY_WAVELENGTH;
    let (_, dx1, dz1) = noise2(x, z, SEED_EDDY);
    let (_, dx2, dz2) = noise2(x * 2.0, z * 2.0, SEED_EDDY2);
    // `ψ = n1 + 0.5·n2(2·)`: the half amplitude and the doubled frame cancel in the gradient.
    let (dx, dz) = (dx1 + dx2, dz1 + dz2);
    let (bob, _, _) = noise2(x + 37.0, z + 59.0, SEED_BOB);
    // The gradient is taken in the lattice frame, so the gain is the swirl in yd/s at unit
    // slope whatever the wavelength; the wavelength only sets how large the eddies are.
    Vec3::new(dz, 0.0, -dx) * EDDY_SPEED + Vec3::Y * (bob * BOB_SPEED)
}

/// `current` eased toward `target` with time constant `tau`, frame-rate independent.
fn ease(current: f32, target: f32, dt: f32, tau: f32) -> f32 {
    current + (target - current) * (1.0 - (-dt / tau).exp())
}

/// The shortest signed arc from `from` to `to`, radians.
fn arc(from: f32, to: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let mut d = (to - from) % TAU;
    if d > PI {
        d -= TAU;
    } else if d < -PI {
        d += TAU;
    }
    d
}

/// Wraps a volume-relative offset back into the box; true when any axis wrapped.
fn wrap(mut rel: Vec3) -> (Vec3, bool) {
    let mut wrapped = false;
    for (v, half) in [
        (&mut rel.x, VOL_HALF_XY),
        (&mut rel.y, VOL_HALF_Y),
        (&mut rel.z, VOL_HALF_XY),
    ] {
        if v.abs() > half {
            // `rem_euclid` wraps any magnitude in one step, so a teleport folds cleanly too.
            *v = (*v + half).rem_euclid(2.0 * half) - half;
            wrapped = true;
        }
    }
    (rel, wrapped)
}

/// A fresh grain, uniform in the volume, lifted to the ground skim where the ground is higher.
fn spawn(
    rng: &mut u32,
    vol_c: Vec3,
    cast_plane: f32,
    heights: &mut HeightCache,
    spatial: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> Grain {
    let mut pos = vol_c
        + Vec3::new(
            (rand01(rng) - 0.5) * 2.0 * VOL_HALF_XY,
            (rand01(rng) - 0.5) * 2.0 * VOL_HALF_Y,
            (rand01(rng) - 0.5) * 2.0 * VOL_HALF_XY,
        );
    let cell = HeightCache::key(pos.x, pos.z);
    let land_y = heights.ground_y(pos.x, pos.z, cast_plane, spatial, filter);
    pos.y = pos.y.max(land_y + GROUND_SKIM);
    Grain {
        pos,
        vel: Vec3::ZERO,
        land_y,
        cell,
        age: 0.0,
        speed: 1.0 + (rand01(rng) - 0.5) * 2.0 * SPEED_JITTER,
        size: 1.0 + (rand01(rng) - 0.5) * 2.0 * SIZE_JITTER,
    }
}

/// The storm's frame: ease the heading and density, advance the gust and drift, advect, wrap,
/// land, and keep the grain count at the budget times the weather ramp.
#[allow(clippy::too_many_arguments)] // the precip sim's shared inputs, as `run_kind` takes them
pub(super) fn run_storm(
    storm: &mut Storm,
    scale: f32,
    weather: &WeatherState,
    wind: &WeatherWind,
    heights: &mut HeightCache,
    spatial: &SpatialQuery,
    filter: &SpatialQueryFilter,
    dt: f32,
    cam_pos: Vec3,
) {
    let target = weather.density_for(WeatherKind::Sand);
    storm.density = ease(storm.density, target, dt, DENSITY_TAU_S);
    if storm.density < 1e-3 && target == 0.0 {
        storm.density = 0.0;
        storm.grains.clear();
        return;
    }
    storm.heading += arc(storm.heading, wind.heading_wow()) * (1.0 - (-dt / HEADING_TAU_S).exp());

    storm.t += dt;
    let gust = gust01(storm.t);
    storm.vis = GUST_ALPHA_FLOOR + (1.0 - GUST_ALPHA_FLOOR) * gust;
    let speed = STORM_SPEED * (1.0 + GUST_SPEED_SWING * gust.mul_add(2.0, -1.0));
    // The mist stream's own direction (`DRIFT_AZ_CENTER` in the heading frame), so grains and
    // murk agree on where the storm blows.
    let dir = Quat::from_rotation_y(storm.heading) * wow_azimuth_to_bevy(super::DRIFT_AZ_CENTER);
    let wind_v = dir * speed - Vec3::Y * STORM_SINK;
    storm.drift += dir * (speed * dt);
    let drift = storm.drift;

    let vol_c = cam_pos + Vec3::Y * VOL_LIFT;
    // The drops' own cast plane, so this shares the height cache instead of thrashing it.
    let cast_plane = cam_pos.y + super::SAND_Z_OFF;
    let want =
        ((STORM_GRAINS as f32 * scale * storm.density).round() as usize).min(STORM_GRAINS * 4);
    let Storm { grains, rng, .. } = storm;
    grains.truncate(want);
    while grains.len() < want {
        grains.push(spawn(rng, vol_c, cast_plane, heights, spatial, filter));
    }
    for g in grains.iter_mut() {
        g.vel = wind_v * g.speed + eddy(g.pos, drift);
        g.pos += g.vel * dt;
        g.age += dt;
        let (rel, wrapped) = wrap(g.pos - vol_c);
        if wrapped {
            g.pos = vol_c + rel;
            g.age = 0.0;
            g.cell = HeightCache::key(g.pos.x, g.pos.z);
            g.land_y = heights.ground_y(g.pos.x, g.pos.z, cast_plane, spatial, filter);
        } else {
            let cell = HeightCache::key(g.pos.x, g.pos.z);
            if cell != g.cell {
                g.cell = cell;
                g.land_y = heights.ground_y(g.pos.x, g.pos.z, cast_plane, spatial, filter);
            }
        }
        if g.pos.y < g.land_y + GROUND_SKIM {
            // Dead against the ground or a roof: reborn elsewhere, fading in from zero.
            *g = spawn(rng, vol_c, cast_plane, heights, spatial, filter);
        }
    }
}

/// Storm grains on the effect stream: camera-relative quads stretched along each grain's motion,
/// in the fog colour like the reference grains (`push_grains`), alpha from the re-fade ramp, the
/// distance fade (squared toward the far edge, so depth reads) and the gust wave.
pub(super) fn push_storm(
    out: &mut Vec<EffectVertex>,
    storm: &Storm,
    view: &FlakeView,
    fog_color: [f32; 3],
) {
    let half_w_gain = STORM_PX * view.world_per_px;
    for g in &storm.grains {
        let to_grain = g.pos - view.eye;
        let z = to_grain.dot(view.forward);
        if z <= 0.0 {
            continue; // behind the eye, where the pixel-to-world map is undefined
        }
        let dist = to_grain.length();
        let fade = (1.0 - dist / FADE_FAR).clamp(0.0, 1.0);
        if fade <= 0.0 {
            continue;
        }
        let alpha =
            (g.age / REFADE_S).clamp(0.0, 1.0) * fade * fade.mul_add(0.65, 0.35) * storm.vis;
        let axis = g.vel.normalize_or(Vec3::X);
        let near_len = (1.5 - dist / NEAR_LEN_KNEE).clamp(0.7, 1.5);
        let half_len =
            (g.vel.length() * STRETCH_S).clamp(STRETCH_MIN, STRETCH_MAX) * g.size * near_len;
        let l = axis * half_len;
        let right =
            (-to_grain / dist).cross(axis).normalize_or(view.right) * (g.size * half_w_gain * z);
        // Perimeter order (bl, br, tr, tl) for the stream's quad-index pattern.
        for (pos, uv) in [
            (to_grain - l - right, [0.0, 1.0]),
            (to_grain + l - right, [1.0, 1.0]),
            (to_grain + l + right, [1.0, 0.0]),
            (to_grain - l + right, [0.0, 0.0]),
        ] {
            out.push(EffectVertex {
                pos: pos.to_array(),
                uv,
                color: [fog_color[0], fog_color[1], fog_color[2], alpha],
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The curl construction's point: numeric planar divergence stays a rounding error against
    /// the field's own magnitude, so grains cannot bunch into clumps.
    #[test]
    fn the_eddy_field_is_divergence_free_in_the_plane() {
        let eps = 0.05;
        let mut max_div = 0.0f32;
        let mut max_mag = 0.0f32;
        for i in 0..40 {
            for j in 0..40 {
                let p = Vec3::new(i as f32 * 3.7 - 70.0, 0.0, j as f32 * 2.9 - 55.0);
                let vx1 = eddy(p + Vec3::X * eps, Vec3::ZERO).x;
                let vx0 = eddy(p - Vec3::X * eps, Vec3::ZERO).x;
                let vz1 = eddy(p + Vec3::Z * eps, Vec3::ZERO).z;
                let vz0 = eddy(p - Vec3::Z * eps, Vec3::ZERO).z;
                let div = (vx1 - vx0 + vz1 - vz0) / (2.0 * eps);
                max_div = max_div.max(div.abs());
                max_mag = max_mag.max(eddy(p, Vec3::ZERO).with_y(0.0).length());
            }
        }
        assert!(
            max_mag > 1.0,
            "the eddies must actually swirl, got {max_mag}"
        );
        assert!(
            max_div < max_mag * 0.05,
            "planar divergence {max_div} against swirl {max_mag}"
        );
    }

    /// Advecting the frame translates the eddies exactly: an eddy seen at `p` today is at
    /// `p + Δdrift` after the wind has carried the frame by `Δdrift`.
    #[test]
    fn eddies_travel_with_the_drift_frame() {
        let carried = Vec3::new(123.4, 0.0, -56.7);
        for i in 0..20 {
            let p = Vec3::new(i as f32 * 5.1, 0.0, i as f32 * -3.3);
            let before = eddy(p, Vec3::ZERO);
            let after = eddy(p + carried, carried);
            assert!(
                (before - after).length() < 1e-3,
                "eddy at {p:?} moved: {before:?} vs {after:?}"
            );
        }
    }

    /// The gust wave stays in 0..1 and actually surges and lulls over tens of seconds.
    #[test]
    fn the_gust_wave_surges_and_lulls() {
        let (mut lo, mut hi) = (1.0f32, 0.0f32);
        let mut t = 0.0;
        while t < 120.0 {
            let g = gust01(t);
            assert!((0.0..=1.0).contains(&g));
            lo = lo.min(g);
            hi = hi.max(g);
            t += 1.0 / 30.0;
        }
        assert!(lo < 0.35 && hi > 0.65, "gust span {lo:.2}..{hi:.2} is flat");
        // Adjacent samples move smoothly: no pops at the lattice joints.
        let step = (gust01(10.0) - gust01(10.0 + 1.0 / 60.0)).abs();
        assert!(step < 0.05, "a frame step moved the gust by {step}");
    }

    #[test]
    fn the_wrap_keeps_grains_in_the_volume() {
        for rel in [
            Vec3::new(VOL_HALF_XY + 3.0, 0.0, 0.0),
            Vec3::new(0.0, -VOL_HALF_Y - 1.0, 0.0),
            Vec3::new(-VOL_HALF_XY - 0.5, VOL_HALF_Y + 0.5, VOL_HALF_XY + 10.0),
        ] {
            let (w, wrapped) = wrap(rel);
            assert!(wrapped);
            assert!(
                w.x.abs() <= VOL_HALF_XY && w.y.abs() <= VOL_HALF_Y && w.z.abs() <= VOL_HALF_XY
            );
        }
        let inside = Vec3::new(1.0, -2.0, 3.0);
        assert_eq!(wrap(inside), (inside, false));
    }

    /// The downwind face sits at or past the fade's end, so a wrap never pops a visible grain.
    #[test]
    fn the_fade_ends_inside_the_volume() {
        const { assert!(FADE_FAR <= VOL_HALF_XY) }
    }

    #[test]
    fn the_density_ease_drains_a_cut_in_about_a_second() {
        let mut d = 1.0f32;
        let dt = 1.0 / 60.0;
        let mut t = 0.0;
        while d > 0.05 {
            d = ease(d, 0.0, dt, DENSITY_TAU_S);
            t += dt;
            assert!(t < 5.0, "the drain must finish within seconds");
        }
        assert!(t > 0.5, "but not pop within a frame, drained in {t:.2} s");
    }

    #[test]
    fn the_heading_arc_takes_the_short_way_round() {
        use std::f32::consts::PI;
        assert!((arc(0.1, -0.1) + 0.2).abs() < 1e-6);
        assert!(
            (arc(PI - 0.1, -PI + 0.1) - 0.2).abs() < 1e-5,
            "across the seam"
        );
    }

    fn test_view() -> FlakeView {
        FlakeView {
            eye: Vec3::ZERO,
            forward: Vec3::NEG_Z,
            right: Vec3::X,
            up: Vec3::Y,
            world_per_px: (std::f32::consts::FRAC_PI_4 * 0.5).tan() / 800.0,
        }
    }

    fn grain_at(pos: Vec3, vel: Vec3, age: f32) -> Grain {
        Grain {
            pos,
            vel,
            land_y: -1000.0,
            cell: (0, 0),
            age,
            speed: 1.0,
            size: 1.0,
        }
    }

    fn storm_with(grains: Vec<Grain>) -> Storm {
        Storm {
            grains,
            vis: 1.0,
            ..Default::default()
        }
    }

    /// The quad's long axis is the velocity: the streak reads as motion.
    #[test]
    fn the_streak_stretches_along_the_motion() {
        let vel = Vec3::new(20.0, -2.0, 0.0);
        let storm = storm_with(vec![grain_at(Vec3::new(0.0, 0.0, -10.0), vel, 5.0)]);
        let mut out = Vec::new();
        push_storm(&mut out, &storm, &test_view(), [1.0, 0.8, 0.6]);
        assert_eq!(out.len(), 4);
        let a = Vec3::from(out[0].pos);
        let b = Vec3::from(out[1].pos);
        let long = b - a;
        assert!(
            long.normalize().dot(vel.normalize()).abs() > 0.999,
            "long edge {long:?} is off the velocity {vel:?}"
        );
        // At 20.1 yd/s the stretch is within the clamp: 2·0.045·|v|, times the near boost.
        let want = 2.0 * (vel.length() * STRETCH_S) * (1.5 - 10.0 / NEAR_LEN_KNEE);
        assert!(
            (long.length() - want).abs() < 1e-3,
            "{} vs {want}",
            long.length()
        );
    }

    /// Near bright and long, far faint and gone: the depth layering.
    #[test]
    fn grains_fade_and_die_with_distance() {
        let vel = Vec3::X * 20.0;
        let alpha_at = |d: f32| {
            let storm = storm_with(vec![grain_at(Vec3::new(0.0, 0.0, -d), vel, 5.0)]);
            let mut out = Vec::new();
            push_storm(&mut out, &storm, &test_view(), [1.0, 1.0, 1.0]);
            out.first().map(|v| v.color[3])
        };
        let near = alpha_at(5.0).unwrap();
        let mid = alpha_at(20.0).unwrap();
        assert!(near > mid && mid > 0.0, "near {near}, mid {mid}");
        assert!(alpha_at(45.0).is_none(), "past the fade nothing draws");
        // Behind the eye nothing draws either.
        let storm = storm_with(vec![grain_at(Vec3::new(0.0, 0.0, 10.0), vel, 5.0)]);
        let mut out = Vec::new();
        push_storm(&mut out, &storm, &test_view(), [1.0, 1.0, 1.0]);
        assert!(out.is_empty());
    }

    /// A reborn grain fades in over the re-fade ramp, and wears the fog colour.
    #[test]
    fn a_reborn_grain_fades_in_wearing_the_fog_colour() {
        let fog = [0.9, 0.7, 0.5];
        let alpha_of = |age: f32| {
            let storm = storm_with(vec![grain_at(Vec3::new(0.0, 0.0, -5.0), Vec3::X, age)]);
            let mut out = Vec::new();
            push_storm(&mut out, &storm, &test_view(), fog);
            assert_eq!(&out[0].color[..3], &fog);
            out[0].color[3]
        };
        assert!(alpha_of(0.0) < 1e-6, "born invisible");
        assert!(alpha_of(REFADE_S * 0.5) > 0.0);
        assert!(alpha_of(REFADE_S) > alpha_of(REFADE_S * 0.5));
    }
}
