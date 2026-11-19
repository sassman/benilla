//! Fork enhancement (`benilla_enhanced::water_reflections`): screen-space reflections on water.
//! A mirrored second render of the world is out of reach while benilla's own passes serve one
//! camera, so the water reflects what the camera already drew: this module copies the opaque
//! scene, colour and eye depth, into an image the liquid material binds, and `liquid.wgsl`
//! marches each pixel's mirrored ray across it.

use bevy::asset::RenderAssetUsages;
use bevy::core_pipeline::core_3d::graph::{Core3d, Node3d};
use bevy::core_pipeline::FullscreenShader;
use bevy::ecs::query::QueryItem;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_graph::{
    NodeRunError, RenderGraphContext, RenderGraphExt, RenderLabel, ViewNode, ViewNodeRunner,
};
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice};
use bevy::render::texture::GpuImage;
use bevy::render::view::{
    Msaa, ViewDepthTexture, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms,
};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::ShaderDefVal;

/// The copy's size. Rays read it by screen UV, so it need not match the window; a quarter of a
/// 4K frame's pixels keeps the copy and the march's reads cheap, and ripples hide the softness.
const SCENE_SIZE: (u32, u32) = (1280, 720);
/// Colour as the scene's own gamma values, eye depth in yards in alpha.
const SCENE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// The opaque scene's copy, which every lit liquid material binds.
#[derive(Resource, Clone, ExtractResource)]
pub struct ReflectionScene(pub Handle<Image>);

/// Create the copy's image; `None` with the enhancement off, where the material binds bevy's
/// fallback texture and the shader never reads it.
pub fn reflection_scene(images: &mut Assets<Image>) -> Option<ReflectionScene> {
    benilla_enhanced::water_reflections()?;
    let mut image = Image::new_fill(
        Extent3d {
            width: SCENE_SIZE.0,
            height: SCENE_SIZE.1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0; 8],
        SCENE_FORMAT,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage =
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
    // Linear, so a ray landing between texels blends; clamped, so a ray leaving the screen
    // repeats the edge until its fade takes it out.
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    Some(ReflectionScene(images.add(image)))
}

pub struct EnhancedReflectPlugin;

impl Plugin for EnhancedReflectPlugin {
    fn build(&self, app: &mut App) {
        if benilla_enhanced::water_reflections().is_none() {
            return;
        }
        app.add_plugins((
            ExtractComponentPlugin::<ReflectView>::default(),
            ExtractResourcePlugin::<ReflectionScene>::default(),
        ))
        .add_systems(Update, mark_world_camera);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(bevy::render::RenderStartup, init_pipeline)
            .add_systems(Render, prepare_copy.in_set(RenderSystems::PrepareResources))
            .add_render_graph_node::<ViewNodeRunner<SceneCopyNode>>(Core3d, SceneCopyLabel)
            // After everything opaque, before the water that reads it.
            .add_render_graph_edges(
                Core3d,
                (
                    Node3d::MainOpaquePass,
                    SceneCopyLabel,
                    Node3d::MainTransmissivePass,
                ),
            );
        // The copy takes the scene with its ambient occlusion in.
        if benilla_enhanced::ambient_occlusion().is_some() {
            render_app.add_render_graph_edge(Core3d, crate::enhanced_ao::AoLabel, SceneCopyLabel);
        }
    }
}

/// Marks the world camera, the one view the copy is taken from.
#[derive(Component, Clone, Copy, Default, ExtractComponent)]
struct ReflectView;

/// Mark the world camera, again whenever it respawns, and let its depth texture be sampled.
#[allow(clippy::type_complexity)]
fn mark_world_camera(
    mut commands: Commands,
    mut cams: Query<
        (Entity, &mut Camera3d),
        (With<crate::view::WorldCamera>, Without<ReflectView>),
    >,
) {
    for (entity, mut camera) in &mut cams {
        let usages = TextureUsages::from(camera.depth_texture_usages)
            | TextureUsages::RENDER_ATTACHMENT
            | TextureUsages::TEXTURE_BINDING;
        camera.depth_texture_usages = usages.into();
        commands.entity(entity).insert(ReflectView);
    }
}

#[derive(Resource)]
struct CopyPipeline {
    shader: Handle<Shader>,
    fullscreen: FullscreenShader,
    sampler: Sampler,
    /// Keyed on the view's sample count, which picks the depth binding's type.
    built_for: Option<u32>,
    layout: Option<BindGroupLayoutDescriptor>,
    pipeline: CachedRenderPipelineId,
}

fn init_pipeline(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
    render_device: Res<RenderDevice>,
) {
    commands.insert_resource(CopyPipeline {
        shader: asset_server.load("embedded://benilla_world/shaders/enh_scene_copy.wgsl"),
        fullscreen: fullscreen.clone(),
        sampler: render_device.create_sampler(&SamplerDescriptor {
            label: Some("enh_scene_copy"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }),
        built_for: None,
        layout: None,
        pipeline: CachedRenderPipelineId::INVALID,
    });
}

fn prepare_copy(
    mut pipe: ResMut<CopyPipeline>,
    pipeline_cache: Res<PipelineCache>,
    views: Query<&Msaa, With<ReflectView>>,
) {
    let Some(msaa) = views.iter().next() else {
        return;
    };
    let samples = msaa.samples();
    if pipe.built_for == Some(samples) {
        return;
    }
    let depth_entry = if samples > 1 {
        texture_depth_2d_multisampled()
    } else {
        texture_depth_2d()
    };
    let layout = BindGroupLayoutDescriptor::new(
        "enh_scene_copy_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                uniform_buffer::<ViewUniform>(true),
                depth_entry,
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
            ),
        ),
    );
    let mut defs: Vec<ShaderDefVal> = vec![];
    if samples > 1 {
        defs.push("MULTISAMPLED".into());
    }
    pipe.pipeline = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("enh_scene_copy".into()),
        layout: vec![layout.clone()],
        vertex: pipe.fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: pipe.shader.clone(),
            shader_defs: defs,
            entry_point: Some("fs_copy".into()),
            targets: vec![Some(ColorTargetState {
                format: SCENE_FORMAT,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
        }),
        ..default()
    });
    pipe.layout = Some(layout);
    pipe.built_for = Some(samples);
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
struct SceneCopyLabel;

#[derive(Default)]
struct SceneCopyNode;

impl ViewNode for SceneCopyNode {
    type ViewQuery = (
        &'static ViewTarget,
        &'static ViewDepthTexture,
        &'static ViewUniformOffset,
        &'static ReflectView,
    );

    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        (target, depth, view_offset, _marker): QueryItem<'w, '_, Self::ViewQuery>,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let pipe = world.resource::<CopyPipeline>();
        let pipeline_cache = world.resource::<PipelineCache>();
        let (Some(pipeline), Some(layout), Some(scene)) = (
            pipeline_cache.get_render_pipeline(pipe.pipeline),
            pipe.layout.as_ref(),
            world.get_resource::<ReflectionScene>(),
        ) else {
            return Ok(());
        };
        let Some(image) = world.resource::<RenderAssets<GpuImage>>().get(scene.0.id()) else {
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
        // The resolved colour: the opaque pass has just resolved its samples into it.
        let bind = render_context.render_device().create_bind_group(
            "enh_scene_copy",
            &pipeline_cache.get_bind_group_layout(layout),
            &BindGroupEntries::sequential((
                view_binding,
                depth.view(),
                target.main_texture_view(),
                &pipe.sampler,
            )),
        );
        let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("enh_scene_copy"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &image.texture_view,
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
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, &bind, &[view_offset.offset]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}
