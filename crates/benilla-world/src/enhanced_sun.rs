//! Fork enhancement (`benilla_enhanced::sun_shadows`): a Bevy sun that only casts. The world
//! shaders light by the reference's laws and read no Bevy light; this one exists for its cascaded
//! shadow map, which `terrain.wgsl` and `wow_model.wgsl` sample.

use bevy::light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, NotShadowCaster};
use bevy::prelude::*;

use benilla_assets::materials::{TerrainMaterial, WowModelMaterial};

use crate::lighting::{LightingConsumeSet, WowLighting};

/// The shadow sun, one per world.
#[derive(Component)]
struct ShadowSun;

/// How far from the camera shadows are drawn, in yards.
const SHADOW_REACH: f32 = 220.0;

pub struct EnhancedSunPlugin;

impl Plugin for EnhancedSunPlugin {
    fn build(&self, app: &mut App) {
        if !benilla_enhanced::sun_shadows() {
            return;
        }
        app.insert_resource(DirectionalLightShadowMap { size: 4096 })
            .add_systems(Startup, spawn_sun)
            .add_systems(Update, aim_sun.in_set(LightingConsumeSet))
            .add_systems(PostUpdate, mute_non_casters);
    }
}

fn spawn_sun(mut commands: Commands) {
    commands.spawn((
        ShadowSun,
        DirectionalLight {
            shadows_enabled: true,
            // So the colour reaches the shaders unscaled (`aim_sun`).
            illuminance: 1.0,
            ..default()
        },
        CascadeShadowConfigBuilder {
            num_cascades: 4,
            first_cascade_far_bound: 18.0,
            maximum_distance: SHADOW_REACH,
            ..default()
        }
        .build(),
        Transform::default(),
    ));
}

/// The light travels along `WowLighting::sun_dir`, the direction the reference lights from. No
/// shader reads its colour as light, so the colour carries the tuning to the world shaders: red
/// the shadow strength on the ground and the models, green the strength on liquid with the day
/// share folded in, blue the day share, which at 0 hands the baked shade back.
fn aim_sun(
    lighting: Res<WowLighting>,
    mut sun: Query<(&mut Transform, &mut DirectionalLight), With<ShadowSun>>,
) {
    let dir = lighting.sun_dir;
    if dir.length_squared() < 1e-6 {
        return;
    }
    // The sun flare's day envelope is the reference's own answer to "is the sun up".
    let day = if benilla_enhanced::shadow_night() {
        1.0
    } else {
        lighting.sun_flare_dn.clamp(0.0, 1.0)
    };
    let strength = benilla_enhanced::shadow_strength();
    let color = Color::linear_rgb(
        strength,
        strength * benilla_enhanced::shadow_water() * day,
        day,
    );
    for (mut xf, mut light) in &mut sun {
        let up = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        *xf = Transform::default().looking_to(dir, up);
        if light.color != color {
            light.color = color;
        }
    }
}

/// Only the ground and the models cast: every mesh casts in Bevy unless told otherwise, and the
/// sky dome, the clouds, the far mountains, the water and a skybox all stand between the sun and
/// the world.
#[allow(clippy::type_complexity)]
fn mute_non_casters(
    mut commands: Commands,
    fresh: Query<
        (
            Entity,
            Has<MeshMaterial3d<TerrainMaterial>>,
            Has<MeshMaterial3d<WowModelMaterial>>,
            Has<crate::skybox::SkyboxPart>,
        ),
        (Added<Mesh3d>, Without<NotShadowCaster>),
    >,
) {
    for (entity, terrain, model, skybox) in &fresh {
        if !(terrain || model) || skybox {
            commands.entity(entity).try_insert(NotShadowCaster);
        }
    }
}
