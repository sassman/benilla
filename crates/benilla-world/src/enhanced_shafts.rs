//! Fork enhancement (`benilla_enhanced::light_shafts`): sunlight scattered in the air over the
//! world view, marched against the sun's shadow map after the blended pass. The method is in
//! `enh_shafts.wgsl`. It needs the shadow sun of [`crate::enhanced_sun`] and is inert without it.

use bevy::core_pipeline::core_3d::graph::{Core3d, Node3d};
use bevy::core_pipeline::FullscreenShader;
use bevy::ecs::query::QueryItem;
use bevy::pbr::{
    GpuLights, LightMeta, ShadowSamplers, ViewLightsUniformOffset, ViewShadowBindings,
    MAX_CASCADES_PER_LIGHT, MAX_DIRECTIONAL_LIGHTS,
};
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_graph::{
    NodeRunError, RenderGraphContext, RenderGraphExt, RenderLabel, ViewNode, ViewNodeRunner,
};
use bevy::render::render_resource::binding_types::{
    sampler, storage_buffer_read_only_sized, texture_2d, texture_2d_array, texture_depth_2d,
    texture_depth_2d_multisampled, uniform_buffer,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice};
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{
    ExtractedView, Msaa, ViewDepthTexture, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms,
};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::ShaderDefVal;

use crate::lighting::SharedLightBuffer;

/// The scattered amount's format: one channel, 0 none.
const SHAFT_FORMAT: TextureFormat = TextureFormat::R8Unorm;

pub struct EnhancedShaftsPlugin;

impl Plugin for EnhancedShaftsPlugin {
    fn build(&self, app: &mut App) {
        if benilla_enhanced::light_shafts().is_none() || !benilla_enhanced::sun_shadows() {
            return;
        }
        app.add_plugins(ExtractComponentPlugin::<ShaftView>::default())
            .add_systems(Update, mark_world_camera);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(bevy::render::RenderStartup, init_pipelines)
            .add_systems(
                Render,
                prepare_shafts.in_set(RenderSystems::PrepareResources),
            )
            .add_render_graph_node::<ViewNodeRunner<ShaftNode>>(Core3d, ShaftLabel)
            // After the blended pass, so the air in front of water is lit too.
            .add_render_graph_edges(
                Core3d,
                (Node3d::MainTransparentPass, ShaftLabel, Node3d::EndMainPass),
            );
    }
}

/// Marks the world camera: the portrait booths' views take no shaft pass.
#[derive(Component, Clone, Copy, Default, ExtractComponent)]
struct ShaftView;

/// Mark the world camera, again whenever it respawns, and let its depth texture be sampled.
#[allow(clippy::type_complexity)]
fn mark_world_camera(
    mut commands: Commands,
    mut cams: Query<(Entity, &mut Camera3d), (With<crate::view::WorldCamera>, Without<ShaftView>)>,
) {
    for (entity, mut camera) in &mut cams {
        let usages = TextureUsages::from(camera.depth_texture_usages)
            | TextureUsages::RENDER_ATTACHMENT
            | TextureUsages::TEXTURE_BINDING;
        camera.depth_texture_usages = usages.into();
        commands.entity(entity).insert(ShaftView);
    }
}

#[derive(Resource)]
struct ShaftPipelines {
    shader: Handle<Shader>,
    fullscreen: FullscreenShader,
    /// Keyed on the view's sample count and colour format, which both passes' pipelines follow.
    built_for: Option<(u32, TextureFormat)>,
    gather_layout: Option<BindGroupLayoutDescriptor>,
    composite_layout: Option<BindGroupLayoutDescriptor>,
    gather: CachedRenderPipelineId,
    composite: CachedRenderPipelineId,
}

fn init_pipelines(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    commands.insert_resource(ShaftPipelines {
        shader: asset_server.load("embedded://benilla_world/shaders/enh_shafts.wgsl"),
        fullscreen: fullscreen.clone(),
        built_for: None,
        gather_layout: None,
        composite_layout: None,
        gather: CachedRenderPipelineId::INVALID,
        composite: CachedRenderPipelineId::INVALID,
    });
}

/// The view's scattered amount, the gather pass's target.
#[derive(Component)]
struct ShaftTexture(CachedTexture);

/// Build the two pipelines for the world view's sample count and format, and size its texture.
fn prepare_shafts(
    mut commands: Commands,
    mut pipes: ResMut<ShaftPipelines>,
    pipeline_cache: Res<PipelineCache>,
    render_device: Res<RenderDevice>,
    mut texture_cache: ResMut<TextureCache>,
    views: Query<(Entity, &ExtractedView, &Msaa), With<ShaftView>>,
) {
    let Some(strength) = benilla_enhanced::light_shafts() else {
        return;
    };
    for (entity, view, msaa) in &views {
        let format = if view.hdr {
            ViewTarget::TEXTURE_FORMAT_HDR
        } else {
            TextureFormat::bevy_default()
        };
        let samples = msaa.samples();
        if pipes.built_for != Some((samples, format)) {
            let depth_entry = if samples > 1 {
                texture_depth_2d_multisampled()
            } else {
                texture_depth_2d()
            };
            // The scene's depth, bevy's light uniform with its cascade array and comparison
            // sampler, and the shared global light for the sun's colour and direction.
            let common = (
                uniform_buffer::<ViewUniform>(true),
                depth_entry,
                uniform_buffer::<GpuLights>(true),
                texture_2d_array(TextureSampleType::Depth),
                sampler(SamplerBindingType::Comparison),
                storage_buffer_read_only_sized(false, None),
            );
            let gather_layout = BindGroupLayoutDescriptor::new(
                "enh_shafts_gather_layout",
                &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, common),
            );
            let composite_layout = BindGroupLayoutDescriptor::new(
                "enh_shafts_composite_layout",
                &BindGroupLayoutEntries::sequential(
                    ShaderStages::FRAGMENT,
                    (
                        common.0,
                        common.1,
                        common.2,
                        common.3,
                        common.4,
                        common.5,
                        texture_2d(TextureSampleType::Float { filterable: false }),
                    ),
                ),
            );
            let mut defs: Vec<ShaderDefVal> = vec![
                ShaderDefVal::UInt(
                    "MAX_DIRECTIONAL_LIGHTS".into(),
                    MAX_DIRECTIONAL_LIGHTS as u32,
                ),
                ShaderDefVal::UInt(
                    "MAX_CASCADES_PER_LIGHT".into(),
                    MAX_CASCADES_PER_LIGHT as u32,
                ),
            ];
            if samples > 1 {
                defs.push("MULTISAMPLED".into());
            }
            pipes.gather = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("enh_shafts_gather".into()),
                layout: vec![gather_layout.clone()],
                vertex: pipes.fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: pipes.shader.clone(),
                    shader_defs: defs.clone(),
                    entry_point: Some("fs_gather".into()),
                    targets: vec![Some(ColorTargetState {
                        format: SHAFT_FORMAT,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                ..default()
            });
            defs.push("SHAFT_COMPOSITE".into());
            defs.push(ShaderDefVal::UInt(
                "ENH_SHAFT_STRENGTH".into(),
                (strength * 1000.0).round() as u32,
            ));
            // The scattered light adds to the scene's colour and leaves its alpha.
            let add = BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::Zero,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            };
            pipes.composite = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("enh_shafts_composite".into()),
                layout: vec![composite_layout.clone()],
                vertex: pipes.fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: pipes.shader.clone(),
                    shader_defs: defs,
                    entry_point: Some("fs_composite".into()),
                    targets: vec![Some(ColorTargetState {
                        format,
                        blend: Some(add),
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                // Drawn into the scene's own colour attachment, multisampled when the scene is.
                multisample: MultisampleState {
                    count: samples,
                    ..default()
                },
                ..default()
            });
            pipes.gather_layout = Some(gather_layout);
            pipes.composite_layout = Some(composite_layout);
            pipes.built_for = Some((samples, format));
        }
        let texture = texture_cache.get(
            &render_device,
            TextureDescriptor {
                label: Some("enh_shafts"),
                // Half the scene's size, rounded up so the last scene row and column have a texel.
                size: Extent3d {
                    width: view.viewport.z.div_ceil(2),
                    height: view.viewport.w.div_ceil(2),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: SHAFT_FORMAT,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        commands.entity(entity).insert(ShaftTexture(texture));
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
struct ShaftLabel;

#[derive(Default)]
struct ShaftNode;

impl ViewNode for ShaftNode {
    type ViewQuery = (
        &'static ViewTarget,
        &'static ViewDepthTexture,
        &'static ViewUniformOffset,
        &'static ViewShadowBindings,
        &'static ViewLightsUniformOffset,
        &'static ShaftTexture,
        &'static ShaftView,
    );

    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        (target, depth, view_offset, maps, lights_offset, shafts, _marker): QueryItem<
            'w,
            '_,
            Self::ViewQuery,
        >,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let pipes = world.resource::<ShaftPipelines>();
        let pipeline_cache = world.resource::<PipelineCache>();
        let (Some(gather), Some(composite), Some(gather_layout), Some(composite_layout)) = (
            pipeline_cache.get_render_pipeline(pipes.gather),
            pipeline_cache.get_render_pipeline(pipes.composite),
            pipes.gather_layout.as_ref(),
            pipes.composite_layout.as_ref(),
        ) else {
            return Ok(());
        };
        let (Some(view_binding), Some(lights_binding), Some(light)) = (
            world.resource::<ViewUniforms>().uniforms.binding(),
            world.resource::<LightMeta>().view_gpu_lights.binding(),
            world.get_resource::<SharedLightBuffer>(),
        ) else {
            return Ok(());
        };
        // A depth texture without the sampling usage is last frame's, before the camera was
        // marked.
        if !depth
            .texture
            .usage()
            .contains(TextureUsages::TEXTURE_BINDING)
        {
            return Ok(());
        }
        let samplers = world.resource::<ShadowSamplers>();
        let device = render_context.render_device();
        let gather_bind = device.create_bind_group(
            "enh_shafts_gather",
            &pipeline_cache.get_bind_group_layout(gather_layout),
            &BindGroupEntries::sequential((
                view_binding.clone(),
                depth.view(),
                lights_binding.clone(),
                &maps.directional_light_depth_texture_view,
                &samplers.directional_light_comparison_sampler,
                light.0.as_entire_binding(),
            )),
        );
        let composite_bind = device.create_bind_group(
            "enh_shafts_composite",
            &pipeline_cache.get_bind_group_layout(composite_layout),
            &BindGroupEntries::sequential((
                view_binding,
                depth.view(),
                lights_binding,
                &maps.directional_light_depth_texture_view,
                &samplers.directional_light_comparison_sampler,
                light.0.as_entire_binding(),
                &shafts.0.default_view,
            )),
        );
        let offsets = [view_offset.offset, lights_offset.offset];
        {
            let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("enh_shafts_gather"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &shafts.0.default_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(LinearRgba::BLACK.into()),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_render_pipeline(gather);
            pass.set_bind_group(0, &gather_bind, &offsets);
            pass.draw(0..3, 0..1);
        }
        let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("enh_shafts_composite"),
            color_attachments: &[Some(target.get_color_attachment())],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_render_pipeline(composite);
        pass.set_bind_group(0, &composite_bind, &offsets);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}
