//! Fork enhancement (`benilla_enhanced::ambient_occlusion`): screen-space ambient occlusion over
//! the world view, between the opaque and the blended pass. The method is in `enh_ao.wgsl`.
//! Bevy's SSAO is not used: it refuses multisampling and only bevy's own lighting reads it.

use bevy::core_pipeline::core_3d::graph::{Core3d, Node3d};
use bevy::core_pipeline::FullscreenShader;
use bevy::ecs::query::QueryItem;
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_graph::{
    NodeRunError, RenderGraphContext, RenderGraphExt, RenderLabel, ViewNode, ViewNodeRunner,
};
use bevy::render::render_resource::binding_types::{
    texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice};
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{
    ExtractedView, Msaa, ViewDepthTexture, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms,
};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::ShaderDefVal;

/// The occlusion factor's format: one channel, 1.0 unoccluded.
const AO_FORMAT: TextureFormat = TextureFormat::R8Unorm;

pub struct EnhancedAoPlugin;

impl Plugin for EnhancedAoPlugin {
    fn build(&self, app: &mut App) {
        if benilla_enhanced::ambient_occlusion().is_none() {
            return;
        }
        app.add_plugins(ExtractComponentPlugin::<AoView>::default())
            .add_systems(Update, mark_world_camera);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(bevy::render::RenderStartup, init_pipelines)
            .add_systems(Render, prepare_ao.in_set(RenderSystems::PrepareResources))
            .add_render_graph_node::<ViewNodeRunner<AoNode>>(Core3d, AoLabel)
            // After everything opaque has written depth, before anything blended is drawn.
            .add_render_graph_edges(
                Core3d,
                (
                    Node3d::MainOpaquePass,
                    AoLabel,
                    Node3d::MainTransmissivePass,
                ),
            );
    }
}

/// Marks the world camera: the portrait booths' views take no occlusion pass.
#[derive(Component, Clone, Copy, Default, ExtractComponent)]
struct AoView;

/// Mark the world camera, again whenever it respawns, and let its depth texture be sampled.
#[allow(clippy::type_complexity)]
fn mark_world_camera(
    mut commands: Commands,
    mut cams: Query<(Entity, &mut Camera3d), (With<crate::view::WorldCamera>, Without<AoView>)>,
) {
    for (entity, mut camera) in &mut cams {
        let usages = TextureUsages::from(camera.depth_texture_usages)
            | TextureUsages::RENDER_ATTACHMENT
            | TextureUsages::TEXTURE_BINDING;
        camera.depth_texture_usages = usages.into();
        commands.entity(entity).insert(AoView);
    }
}

#[derive(Resource)]
struct AoPipelines {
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
    commands.insert_resource(AoPipelines {
        shader: asset_server.load("embedded://benilla_world/shaders/enh_ao.wgsl"),
        fullscreen: fullscreen.clone(),
        built_for: None,
        gather_layout: None,
        composite_layout: None,
        gather: CachedRenderPipelineId::INVALID,
        composite: CachedRenderPipelineId::INVALID,
    });
}

/// The view's occlusion factor, the gather pass's target.
#[derive(Component)]
struct AoTexture(CachedTexture);

/// Build the two pipelines for the world view's sample count and format, and size its texture.
fn prepare_ao(
    mut commands: Commands,
    mut pipes: ResMut<AoPipelines>,
    pipeline_cache: Res<PipelineCache>,
    render_device: Res<RenderDevice>,
    mut texture_cache: ResMut<TextureCache>,
    views: Query<(Entity, &ExtractedView, &Msaa), With<AoView>>,
) {
    let Some(strength) = benilla_enhanced::ambient_occlusion() else {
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
            let gather_layout = BindGroupLayoutDescriptor::new(
                "enh_ao_gather_layout",
                &BindGroupLayoutEntries::sequential(
                    ShaderStages::FRAGMENT,
                    (uniform_buffer::<ViewUniform>(true), depth_entry),
                ),
            );
            let composite_layout = BindGroupLayoutDescriptor::new(
                "enh_ao_composite_layout",
                &BindGroupLayoutEntries::sequential(
                    ShaderStages::FRAGMENT,
                    (
                        uniform_buffer::<ViewUniform>(true),
                        depth_entry,
                        texture_2d(TextureSampleType::Float { filterable: false }),
                    ),
                ),
            );
            let mut defs: Vec<ShaderDefVal> = vec![];
            if samples > 1 {
                defs.push("MULTISAMPLED".into());
            }
            pipes.gather = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("enh_ao_gather".into()),
                layout: vec![gather_layout.clone()],
                vertex: pipes.fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: pipes.shader.clone(),
                    shader_defs: defs.clone(),
                    entry_point: Some("fs_gather".into()),
                    targets: vec![Some(ColorTargetState {
                        format: AO_FORMAT,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                ..default()
            });
            defs.push("AO_COMPOSITE".into());
            defs.push(ShaderDefVal::UInt(
                "ENH_AO_STRENGTH".into(),
                (strength * 1000.0).round() as u32,
            ));
            // The factor multiplies the colour the opaque pass left and keeps its alpha. Under
            // the debug switch it replaces the colour: the instrument for what was gathered.
            let multiply = BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::Dst,
                    dst_factor: BlendFactor::Zero,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::Zero,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            };
            pipes.composite = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("enh_ao_composite".into()),
                layout: vec![composite_layout.clone()],
                vertex: pipes.fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: pipes.shader.clone(),
                    shader_defs: defs,
                    entry_point: Some("fs_composite".into()),
                    targets: vec![Some(ColorTargetState {
                        format,
                        blend: (!benilla_enhanced::ambient_occlusion_debug()).then_some(multiply),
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
                label: Some("enh_ao"),
                // Half the scene's size, rounded up so the last scene row and column have a texel.
                size: Extent3d {
                    width: view.viewport.z.div_ceil(2),
                    height: view.viewport.w.div_ceil(2),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: AO_FORMAT,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        commands.entity(entity).insert(AoTexture(texture));
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
pub(crate) struct AoLabel;

#[derive(Default)]
struct AoNode;

impl ViewNode for AoNode {
    type ViewQuery = (
        &'static ViewTarget,
        &'static ViewDepthTexture,
        &'static ViewUniformOffset,
        &'static AoTexture,
        &'static AoView,
    );

    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        (target, depth, view_offset, ao, _marker): QueryItem<'w, '_, Self::ViewQuery>,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let pipes = world.resource::<AoPipelines>();
        let pipeline_cache = world.resource::<PipelineCache>();
        let (Some(gather), Some(composite), Some(gather_layout), Some(composite_layout)) = (
            pipeline_cache.get_render_pipeline(pipes.gather),
            pipeline_cache.get_render_pipeline(pipes.composite),
            pipes.gather_layout.as_ref(),
            pipes.composite_layout.as_ref(),
        ) else {
            return Ok(());
        };
        let Some(view_binding) = world.resource::<ViewUniforms>().uniforms.binding() else {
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
        let device = render_context.render_device();
        let gather_bind = device.create_bind_group(
            "enh_ao_gather",
            &pipeline_cache.get_bind_group_layout(gather_layout),
            &BindGroupEntries::sequential((view_binding.clone(), depth.view())),
        );
        let composite_bind = device.create_bind_group(
            "enh_ao_composite",
            &pipeline_cache.get_bind_group_layout(composite_layout),
            &BindGroupEntries::sequential((view_binding, depth.view(), &ao.0.default_view)),
        );
        {
            let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("enh_ao_gather"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &ao.0.default_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(LinearRgba::WHITE.into()),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_render_pipeline(gather);
            pass.set_bind_group(0, &gather_bind, &[view_offset.offset]);
            pass.draw(0..3, 0..1);
        }
        let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("enh_ao_composite"),
            color_attachments: &[Some(target.get_color_attachment())],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_render_pipeline(composite);
        pass.set_bind_group(0, &composite_bind, &[view_offset.offset]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}
