//! Fork enhancement (`benilla_enhanced::bump`): the static pass's relief on the entity path. A
//! placement inside its fade band leaves `static_gx` for ordinary entities, and so do the
//! batches that pass declines; without this they would turn smooth there. The world streamer
//! marks each placed model's materials, `wow_model.wgsl` tilts the normal on a marked one, and
//! where the pack holds a generated map for the texture the material binds it. Characters and
//! creatures are never marked: their skin is painted smooth.

use std::collections::HashMap;
use std::sync::Mutex;

use benilla_assets::materials::WowModelMaterial;
use bevy::asset::LoadState;
use bevy::prelude::*;

use crate::model_render::lazy;

/// `clutter_fade.z` bit 14: placed scenery, which takes the relief and the highlight.
pub(crate) const RELIEF_MARKER: u16 = 1 << 14;
/// `clutter_fade.z` bit 15: the material binds the pack's generated map of its texture.
pub(crate) const MAP_MARKER: u16 = 1 << 15;

/// Markers of a batch the relief stays off: additive and multiply cards carry no lit surface,
/// the depth-prime twin and the sky write no lit colour, and an env map's coordinate is
/// generated per view, so it gives the map no frame.
const DECLINED: u16 = (1 << 2)
    | (1 << 7)
    | (1 << 8)
    | crate::model_render::ZFILL_MARKER
    | crate::model_render::ENV_MAP_MARKER
    | crate::model_render::SKY_DEPTH_MARKER;

struct Relief {
    server: AssetServer,
    /// Per stage-0 texture, the pack URL of its map, or `None` once the pack is known to hold
    /// none; probed once, as the probe stats the disk.
    urls: HashMap<AssetId<Image>, Option<String>>,
    /// Maps still loading, with the texture and material that asked: a map that fails is taken
    /// back off its material, which would otherwise never prepare.
    loading: Vec<(Handle<Image>, AssetId<Image>, AssetId<WowModelMaterial>)>,
}

/// A mutex, not a resource: the material builders it serves run without world access, as
/// [`lazy`]'s own table does.
static STATE: Mutex<Option<Relief>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut Relief) -> R) -> Option<R> {
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map(f)
}

/// Whether a material with marker word `z` still wants the mark.
fn wants(z: u16) -> bool {
    z & (RELIEF_MARKER | DECLINED) == 0
}

/// Mark a placed model's material for the relief and bind its texture's generated map where the
/// pack has one. Idempotent, and a read unless the mark is new: a mutable touch re-prepares.
pub(crate) fn stamp(materials: &mut Assets<WowModelMaterial>, handle: &Handle<WowModelMaterial>) {
    if benilla_enhanced::bump().is_none() {
        return;
    }
    let id = handle.id();
    let Some(Some(texture)) = lazy::with_material(materials, id, |m| {
        wants(m.extension.clutter_fade.z as u16).then(|| m.base.base_color_texture.clone())
    }) else {
        return;
    };
    let map = texture
        .filter(|_| benilla_enhanced::normal_maps())
        .and_then(|tex| {
            with_state(|s| {
                let Relief {
                    server,
                    urls,
                    loading,
                } = s;
                let url = urls
                    .entry(tex.id())
                    .or_insert_with(|| {
                        server
                            .get_path(tex.id())
                            .and_then(|p| benilla_assets::pack_normal_url(p.path().to_str()?))
                    })
                    .clone()?;
                let map: Handle<Image> = server.load(url);
                loading.push((map.clone(), tex.id(), id));
                Some(map)
            })
            .flatten()
        });
    lazy::with_material_mut(materials, id, |m| {
        let mut z = m.extension.clutter_fade.z as u16 | RELIEF_MARKER;
        if map.is_some() {
            z |= MAP_MARKER;
        }
        m.extension.clutter_fade.z = f32::from(z);
        m.extension.normal_map = map;
    });
}

/// Settle the loading maps: a loaded one is done, a failed one leaves its material for the
/// brightness guess and is not asked for again.
fn settle(mut materials: ResMut<Assets<WowModelMaterial>>) {
    let mut failed: Vec<AssetId<WowModelMaterial>> = Vec::new();
    with_state(|s| {
        if s.loading.is_empty() {
            return;
        }
        let Relief {
            server,
            urls,
            loading,
        } = s;
        loading.retain(|(map, tex, mat)| match server.get_load_state(map.id()) {
            Some(LoadState::Loaded) => false,
            Some(LoadState::Failed(_)) => {
                urls.insert(*tex, None);
                failed.push(*mat);
                false
            }
            _ => true,
        });
    });
    for id in failed {
        lazy::with_material_mut(materials.as_mut(), id, |m| {
            m.extension.clutter_fade.z = f32::from(m.extension.clutter_fade.z as u16 & !MAP_MARKER);
            m.extension.normal_map = None;
        });
    }
}

fn init(server: Res<AssetServer>) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Relief {
        server: server.clone(),
        urls: HashMap::new(),
        loading: Vec::new(),
    });
}

pub struct EnhancedReliefPlugin;

impl Plugin for EnhancedReliefPlugin {
    fn build(&self, app: &mut App) {
        if benilla_enhanced::normal_maps() {
            app.add_systems(PreStartup, init)
                .add_systems(Update, settle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_is_taken_once_and_never_by_a_declined_batch() {
        assert!(wants(0));
        // Opaque intent and a fog policy are ordinary scenery bits.
        assert!(wants(
            (1 << 3) | (2 << 4) | crate::model_render::TWIN_CUTOUT_MARKER
        ));
        assert!(!wants(RELIEF_MARKER));
        for declined in [
            1 << 2,
            1 << 7,
            1 << 8,
            crate::model_render::ZFILL_MARKER,
            crate::model_render::ENV_MAP_MARKER,
            crate::model_render::SKY_DEPTH_MARKER,
        ] {
            assert!(!wants(declined), "{declined:#x}");
        }
    }

    #[test]
    fn the_marks_ride_the_marker_word_exactly() {
        // The word reaches the shader as an f32; every marker bit must survive the trip.
        let z = u16::MAX;
        assert_eq!(f32::from(z) as u16, z);
        assert_eq!(RELIEF_MARKER, 16384);
        assert_eq!(MAP_MARKER, 32768);
    }
}
