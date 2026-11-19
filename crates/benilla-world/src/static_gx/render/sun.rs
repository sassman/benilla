//! Fork enhancement (`benilla_enhanced::sun_shadows`): the retained pass and the sun's shadow map.
//! The pass draws outside bevy_pbr, so it neither receives nor casts on its own. Here it binds
//! bevy's shadow map as a third group for `static_gx.wgsl` to sample, and draws its regions into
//! each cascade after bevy's own shadow pass.

use bevy::camera::primitives::Aabb;
use bevy::core_pipeline::core_3d::graph::Node3d;
use bevy::ecs::query::QueryItem;
use bevy::pbr::graph::NodePbr;
use bevy::pbr::{
    GpuLights, LightEntity, LightMeta, ShadowSamplers, ShadowView, ViewLightEntities,
    ViewLightsUniformOffset, ViewShadowBindings, MAX_CASCADES_PER_LIGHT, MAX_DIRECTIONAL_LIGHTS,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::mesh::allocator::MeshAllocator;
use bevy::render::mesh::RenderMesh;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_graph::{
    NodeRunError, RenderGraphContext, RenderGraphExt, RenderLabel, ViewNode, ViewNodeRunner,
};
use bevy::render::render_resource::binding_types::{sampler, texture_2d_array, uniform_buffer};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice};
use bevy::render::view::{ExtractedView, ViewUniformOffset};
use bevy::render::{Render, RenderSystems};
use bevy::shader::ShaderDefVal;

use bevy::core_pipeline::core_3d::graph::Core3d;
use bevy::core_pipeline::core_3d::CORE_3D_DEPTH_FORMAT;

use super::{
    vertex_layout, GxCellDraw, GxCellGpu, GxGpuCache, GxPipelines, GxViewBind, GxWorld,
    StaticGxView,
};

/// How far from the eye a region is kept assembled for the shadow pass, in yards: the shadow
/// reach of `enhanced_sun` plus the length of a tall caster's shadow at the sun's lowest.
pub(super) const CASTER_REACH: f32 = 320.0;

/// Group 2 of the lit pipelines: bevy's light uniform, its cascade array and comparison sampler.
pub(super) fn receive_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "static_gx_sun_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                uniform_buffer::<GpuLights>(true),
                texture_2d_array(TextureSampleType::Depth),
                sampler(SamplerBindingType::Comparison),
            ),
        ),
    )
}

/// The defs `static_gx.wgsl` needs to read the map: the switch and the two array sizes
/// `bevy_pbr::mesh_view_types` is sized by.
pub(super) fn receive_defs() -> [ShaderDefVal; 3] {
    [
        ShaderDefVal::from("WOW_ENH_SUN_SHADOW"),
        ShaderDefVal::UInt(
            "MAX_DIRECTIONAL_LIGHTS".into(),
            MAX_DIRECTIONAL_LIGHTS as u32,
        ),
        ShaderDefVal::UInt(
            "MAX_CASCADES_PER_LIGHT".into(),
            MAX_CASCADES_PER_LIGHT as u32,
        ),
    ]
}

/// The world view's group 2.
#[derive(Component)]
pub(super) struct GxSunBind(pub BindGroup);

fn prepare_sun_bind(
    mut commands: Commands,
    pipes: Res<GxPipelines>,
    pipeline_cache: Res<PipelineCache>,
    render_device: Res<RenderDevice>,
    light_meta: Res<LightMeta>,
    samplers: Res<ShadowSamplers>,
    views: Query<(Entity, &ViewShadowBindings), With<StaticGxView>>,
) {
    let Some(lights) = light_meta.view_gpu_lights.binding() else {
        return;
    };
    let layout = pipeline_cache.get_bind_group_layout(&pipes.sun_layout);
    for (entity, maps) in &views {
        commands
            .entity(entity)
            .insert(GxSunBind(render_device.create_bind_group(
                "static_gx_sun",
                &layout,
                &BindGroupEntries::sequential((
                    lights.clone(),
                    &maps.directional_light_depth_texture_view,
                    &samplers.directional_light_comparison_sampler,
                )),
            )));
    }
}

/// The depth-only pipelines, keyed `(cutout, two_sided)` like the lit ones. The map's format and
/// sample count never change, so they are queued once.
pub(super) fn queue_casters(
    pipes: &mut GxPipelines,
    pipeline_cache: &PipelineCache,
    render_device: &RenderDevice,
    shader: &Handle<Shader>,
) {
    if !pipes.casters.is_empty() {
        return;
    }
    // A caster in front of a cascade's near plane must still cast, as bevy's own casters do.
    let unclipped = render_device
        .features()
        .contains(WgpuFeatures::DEPTH_CLIP_CONTROL);
    for cutout in [false, true] {
        for two_sided in [false, true] {
            let mut defs = vec![];
            if !unclipped {
                defs.push(ShaderDefVal::from("GX_CLAMP_DEPTH"));
            }
            // Fork enhancement: with the pack's normal maps on, the record's x column packs the
            // map layer into its high bits; the caster must mask the albedo layer the same way.
            if benilla_enhanced::normal_maps() {
                defs.push(ShaderDefVal::from("WOW_ENH_NORMAL_MAP"));
            }
            let id = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some(
                    format!(
                        "static_gx caster c{} t{}",
                        u8::from(cutout),
                        u8::from(two_sided)
                    )
                    .into(),
                ),
                layout: vec![pipes.view_layout.clone(), pipes.cell_layout.clone()],
                vertex: VertexState {
                    shader: shader.clone(),
                    shader_defs: defs.clone(),
                    entry_point: Some("caster_vertex".into()),
                    buffers: vec![vertex_layout()],
                },
                // An opaque caster needs no pixel work: depth comes from the rasterizer.
                fragment: cutout.then(|| FragmentState {
                    shader: shader.clone(),
                    shader_defs: defs,
                    entry_point: Some("caster_fragment".into()),
                    targets: vec![],
                }),
                primitive: PrimitiveState {
                    cull_mode: (!two_sided).then_some(Face::Back),
                    unclipped_depth: unclipped,
                    ..Default::default()
                },
                depth_stencil: Some(DepthStencilState {
                    format: CORE_3D_DEPTH_FORMAT,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::GreaterEqual,
                    stencil: StencilState::default(),
                    bias: DepthBiasState::default(),
                }),
                ..default()
            });
            pipes.casters.insert((cutout, two_sided), id);
        }
    }
}

/// Whether a region can throw a shadow into view: its bound within [`CASTER_REACH`] of the eye.
pub(super) fn in_reach(draw: &GxCellDraw, eye: Vec3) -> bool {
    let center = draw.origin + Vec3::from(draw.aabb.center);
    let half = Vec3::from(draw.aabb.half_extents);
    let nearest = eye.clamp(center - half, center + half);
    nearest.distance_squared(eye) <= CASTER_REACH * CASTER_REACH
}

/// Whether a world-space box lies wholly outside one side plane of a cascade. The near and far
/// planes are not tested: depth is unclipped, and a caster above the volume still casts into it.
fn outside_cascade(clip_from_world: &Mat4, origin: Vec3, aabb: &Aabb) -> bool {
    let center = origin + Vec3::from(aabb.center);
    let half = Vec3::from(aabb.half_extents);
    let mut min = Vec2::splat(f32::MAX);
    let mut max = Vec2::splat(f32::MIN);
    for i in 0..8 {
        let sign = Vec3::new(
            if i & 1 == 0 { -1.0 } else { 1.0 },
            if i & 2 == 0 { -1.0 } else { 1.0 },
            if i & 4 == 0 { -1.0 } else { 1.0 },
        );
        // A cascade is orthographic, so w is 1 and clip xy is NDC xy.
        let clip = *clip_from_world * (center + half * sign).extend(1.0);
        min = min.min(clip.xy());
        max = max.max(clip.xy());
    }
    max.x < -1.0 || min.x > 1.0 || max.y < -1.0 || min.y > 1.0
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
struct GxCasterLabel;

/// Draws every assembled region into each of the sun's cascades. It ignores the main view's
/// admission: a region the camera cannot see still shades what it can.
#[derive(Default)]
struct GxCasterNode;

impl ViewNode for GxCasterNode {
    type ViewQuery = (&'static ViewLightEntities, &'static StaticGxView);

    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        (cascades, _marker): QueryItem<'w, '_, Self::ViewQuery>,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let gx = world.resource::<GxWorld>();
        let cache = world.resource::<GxGpuCache>();
        let pipes = world.resource::<GxPipelines>();
        let pipeline_cache = world.resource::<PipelineCache>();
        let Some(view_bind) = world.get_resource::<GxViewBind>() else {
            return Ok(());
        };
        let mut ready: HashMap<(bool, bool), &RenderPipeline> = HashMap::default();
        for (k, id) in &pipes.casters {
            match pipeline_cache.get_render_pipeline(*id) {
                Some(p) => {
                    ready.insert(*k, p);
                }
                None => return Ok(()),
            }
        }
        if ready.is_empty() {
            return Ok(());
        }
        let regions: Vec<(&GxCellGpu, &GxCellDraw)> = (cache.cells.iter())
            .filter_map(|(k, gpu)| Some((gpu, &**gx.cells.get(k)?)))
            .chain((cache.wmos.iter()).filter_map(|(k, gpu)| Some((gpu, &**gx.wmos.get(k)?))))
            .chain((cache.props.iter()).filter_map(|(k, gpu)| Some((gpu, &**gx.props.get(k)?))))
            .collect();
        if regions.is_empty() {
            return Ok(());
        }
        let meshes = world.resource::<RenderAssets<RenderMesh>>();
        let allocator = world.resource::<MeshAllocator>();
        for &cascade in &cascades.lights {
            let (Some(shadow), Some(offset), Some(view), Some(LightEntity::Directional { .. })) = (
                world.get::<ShadowView>(cascade),
                world.get::<ViewUniformOffset>(cascade),
                world.get::<ExtractedView>(cascade),
                world.get::<LightEntity>(cascade),
            ) else {
                continue;
            };
            let clip_from_world = view.clip_from_world.unwrap_or_else(|| {
                view.clip_from_view * view.world_from_view.to_matrix().inverse()
            });
            // Bevy's shadow pass has cleared the cascade; this pass loads and adds to it.
            let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("static_gx_caster"),
                color_attachments: &[],
                depth_stencil_attachment: Some(
                    shadow.depth_attachment.get_attachment(StoreOp::Store),
                ),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &view_bind.0, &[offset.offset]);
            for (gpu, draw) in &regions {
                if outside_cascade(&clip_from_world, draw.origin, &draw.aabb) {
                    continue;
                }
                let Some(mesh) = meshes.get(draw.mesh.id()) else {
                    continue;
                };
                let (Some(vslice), Some(islice)) = (
                    allocator.mesh_vertex_slice(&draw.mesh.id()),
                    allocator.mesh_index_slice(&draw.mesh.id()),
                ) else {
                    continue;
                };
                let index_format = match &mesh.buffer_info {
                    bevy::render::mesh::RenderMeshBufferInfo::Indexed { index_format, .. } => {
                        *index_format
                    }
                    bevy::render::mesh::RenderMeshBufferInfo::NonIndexed => continue,
                };
                pass.set_vertex_buffer(0, vslice.buffer.slice(..));
                pass.set_index_buffer(islice.buffer.slice(..), index_format);
                for run in &gpu.runs {
                    pass.set_render_pipeline(ready[&(run.cutout, run.two_sided)]);
                    pass.set_bind_group(1, &gpu.bind_groups[run.slot].1, &[]);
                    pass.draw_indexed(
                        (islice.range.start + run.index_range.start)
                            ..(islice.range.start + run.index_range.end),
                        i32::try_from(vslice.range.start).unwrap_or(0),
                        0..1,
                    );
                }
            }
        }
        Ok(())
    }
}

/// Wire the shadow half into the render app (called only with sun shadows on).
pub(super) fn build(render_app: &mut SubApp) {
    render_app
        .add_systems(
            Render,
            prepare_sun_bind.in_set(RenderSystems::PrepareBindGroups),
        )
        .add_render_graph_node::<ViewNodeRunner<GxCasterNode>>(Core3d, GxCasterLabel)
        // After bevy's casters, before anything samples the map.
        .add_render_graph_edges(
            Core3d,
            (
                NodePbr::LateShadowPass,
                GxCasterLabel,
                Node3d::StartMainPass,
            ),
        );
}

/// The world view's dynamic offset into the light uniform, the companion of [`GxSunBind`].
pub(super) type SunBindQuery = (
    Option<&'static GxSunBind>,
    Option<&'static ViewLightsUniformOffset>,
);

#[cfg(test)]
mod tests {
    use super::*;

    fn region(origin: Vec3, half: f32) -> GxCellDraw {
        GxCellDraw {
            mesh: Handle::default(),
            origin,
            aabb: Aabb::from_min_max(Vec3::splat(-half), Vec3::splat(half)),
            draws: Vec::new(),
            killed: Vec::new(),
            killed_rev: 0,
            groups: Vec::new(),
            sets: Vec::new(),
        }
    }

    /// Reach is measured to the nearest point of the bound, so a wide region whose centre is far
    /// away still counts once its edge is close.
    #[test]
    fn reach_is_to_the_bounds_nearest_point() {
        let eye = Vec3::ZERO;
        assert!(in_reach(&region(Vec3::new(400.0, 0.0, 0.0), 100.0), eye));
        assert!(!in_reach(&region(Vec3::new(500.0, 0.0, 0.0), 100.0), eye));
        assert!(in_reach(&region(Vec3::ZERO, 10.0), eye));
    }

    /// A box beside the cascade is skipped; one above it, towards the sun, is kept, since it
    /// still casts down into the volume.
    #[test]
    fn a_box_above_the_cascade_still_casts() {
        // A light looking down -Y over a 20 yd square.
        let view = Mat4::look_to_rh(Vec3::ZERO, Vec3::NEG_Y, Vec3::Z);
        let clip = Mat4::orthographic_rh(-10.0, 10.0, -10.0, 10.0, 0.1, 50.0) * view;
        let aabb = Aabb::from_min_max(Vec3::splat(-1.0), Vec3::splat(1.0));
        assert!(!outside_cascade(&clip, Vec3::ZERO, &aabb));
        assert!(!outside_cascade(&clip, Vec3::new(0.0, 500.0, 0.0), &aabb));
        assert!(outside_cascade(&clip, Vec3::new(30.0, 0.0, 0.0), &aabb));
        assert!(outside_cascade(&clip, Vec3::new(0.0, 0.0, -30.0), &aabb));
    }
}
