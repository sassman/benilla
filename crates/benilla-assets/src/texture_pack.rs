//! The fork's texture-pack override (`docs/ENHANCED_ASSETS.md`, "The override"): with
//! `WOW_ENH_TEXTURE_PACK=<dir>` set, a texture present under `<dir>` as a PNG at its archive path
//! loads in place of the install's BLP. Every lookup here starts at
//! [`benilla_enhanced::texture_pack`], so an unset switch touches no filesystem and changes no
//! read.

use benilla_formats::{full_mip_count, BlpMipChain, BlpTexels};

/// The pack-relative PNG path a texture request maps to, or `None` for a request that is not a
/// texture (a model, a tile, an outright `.tga` mip file). The request may carry the sampler
/// marker ([`crate::texture_url`]) and either slash; the result is the pack's layout: forward
/// slashes, lowercase (the archives compare names case-insensitively, so one folded spelling is
/// the lookup key and the pack's own casing resolves on a case-insensitive filesystem), `.png`.
fn pack_relative(name: &str) -> Option<String> {
    let name = match crate::parse_marker(name) {
        Some(m) => format!("{}.{}", m.base, m.ext),
        None => name.to_string(),
    };
    let dot = name.len().checked_sub(4)?;
    if !name[dot..].eq_ignore_ascii_case(".blp") {
        return None;
    }
    Some(format!(
        "{}.png",
        name[..dot].replace('\\', "/").to_ascii_lowercase()
    ))
}

/// The pack's bytes for a texture request, or `None`: the switch off, the request no texture, or
/// no such PNG in the pack.
pub(crate) fn pack_bytes(name: &str) -> Option<Vec<u8>> {
    let dir = benilla_enhanced::texture_pack()?;
    let rel = pack_relative(name)?;
    let bytes = std::fs::read(dir.join(&rel)).ok()?;
    // Every overridden read funnels through here, so one line proves a run used the pack without
    // a pixel diff; per-file hits stay at debug.
    static ANNOUNCED: std::sync::Once = std::sync::Once::new();
    ANNOUNCED.call_once(|| bevy::log::info!("texture pack: serving from {}", dir.display()));
    bevy::log::debug!("texture pack: {rel}");
    Some(bytes)
}

/// [`pack_bytes`] decoded to a mip chain ([`png_chain`]), for the synchronous chain reads.
pub(crate) fn pack_chain(name: &str) -> Option<BlpMipChain> {
    png_chain(&pack_bytes(name)?)
}

/// The pack-relative stem of the generated normal map beside `name`'s diffuse:
/// `scripts/enhance-textures/normals.py` writes `<stem>_n.png` next to each pack PNG.
fn normal_stem(name: &str) -> Option<String> {
    let rel = pack_relative(name)?;
    Some(format!("{}_n", rel.strip_suffix(".png")?))
}

/// The generated normal map beside `name`'s diffuse as a mip chain, or `None`: the switch off,
/// the request no texture, or the pack holds no map. Read straight off the pack dir, never the
/// archives, which hold no `_n` files.
pub(crate) fn pack_normal_chain(name: &str) -> Option<BlpMipChain> {
    let dir = benilla_enhanced::texture_pack()?;
    let stem = normal_stem(name)?;
    png_chain(&std::fs::read(dir.join(format!("{stem}.png"))).ok()?)
}

/// The `mpq://` URL under which the pack serves `name`'s generated normal map, or `None`: the
/// switch off, `name` no texture, or no such map in the pack. The URL ends `.blp` so the BLP
/// loader takes it and [`pack_bytes`] maps it back to the `_n.png`; only the pack can answer it.
/// `name` is the diffuse's asset path without its source prefix, sampler marker and all.
pub fn pack_normal_url(name: &str) -> Option<String> {
    let dir = benilla_enhanced::texture_pack()?;
    let stem = normal_stem(name)?;
    dir.join(format!("{stem}.png"))
        .is_file()
        .then(|| format!("mpq://{stem}.blp"))
}

/// The PNG file signature; a BLP (`BLP2`) or TGA can never start with it.
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Whether `bytes` are a PNG file, by its signature.
pub(crate) fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&PNG_MAGIC)
}

/// A pack PNG as the mip chain the BLP routes carry: RGBA8 pixels and a full chain of generated
/// levels, each halved from the one above. A PNG stores no mips, and a world texture sampled
/// without them would shimmer; triangle-filtered halving in gamma bytes stands in until the pack
/// encodes KTX2 with its own chain. `None` for bytes that are not a PNG, or will not decode.
pub(crate) fn png_chain(bytes: &[u8]) -> Option<BlpMipChain> {
    if !is_png(bytes) {
        return None;
    }
    let decoded = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let mut mips = Vec::with_capacity(full_mip_count(width, height));
    let mut level = decoded;
    loop {
        let (w, h) = level.dimensions();
        mips.push(level.as_raw().clone());
        if w == 1 && h == 1 {
            break;
        }
        level = image::imageops::resize(
            &level,
            (w / 2).max(1),
            (h / 2).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
    Some(BlpMipChain {
        width,
        height,
        texels: BlpTexels::Rgba8Unorm,
        mips,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A texture request in any spelling maps to one pack path; a non-texture maps to none.
    #[test]
    fn a_texture_request_maps_to_its_pack_png() {
        // The Bevy route's spellings: lowercase `/`, with and without the sampler marker.
        for raw in [
            "tileset/durotar/durotardirt.blp",
            "tileset/durotar/durotardirt@cc.blp",
            "tileset/durotar/durotardirt@rct.blp",
        ] {
            assert_eq!(
                pack_relative(raw).as_deref(),
                Some("tileset/durotar/durotardirt.png"),
                "{raw}"
            );
        }
        // The chain route's spelling: normalized backslashes, and the raw mixed case.
        assert_eq!(
            pack_relative("tileset\\durotar\\durotardirt.blp").as_deref(),
            Some("tileset/durotar/durotardirt.png")
        );
        assert_eq!(
            pack_relative("Tileset\\Durotar\\DurotarDirt.BLP").as_deref(),
            Some("tileset/durotar/durotardirt.png")
        );
        // Not textures: models, tiles, an outright `.tga` mip file, a too-short name.
        for raw in [
            "creature/wolf/wolf.m2",
            "world/maps/azeroth/azeroth_32_48.adt",
            "tex/foo_mip1.tga",
            "blp",
        ] {
            assert_eq!(pack_relative(raw), None, "{raw}");
        }
    }

    /// With the switch unset, no request yields pack bytes: the off-default read path is the
    /// archive chain's alone. The `_n` probes touch nothing either.
    #[test]
    fn an_unset_switch_serves_nothing() {
        assert!(benilla_enhanced::texture_pack().is_none());
        assert_eq!(pack_bytes("tileset/durotar/durotardirt.blp"), None);
        assert!(pack_chain("tileset\\durotar\\durotardirt.blp").is_none());
        assert!(pack_normal_chain("tileset/durotar/durotardirt.blp").is_none());
        assert_eq!(pack_normal_url("tileset/durotar/durotardirt.blp"), None);
    }

    /// A texture request's generated normal map sits beside its diffuse as `<stem>_n`, the `_s`
    /// variant keeping its own suffix; a non-texture has none.
    #[test]
    fn a_normal_map_keys_on_its_diffuse_stem() {
        for (raw, stem) in [
            (
                "tileset/durotar/durotardirt.blp",
                "tileset/durotar/durotardirt_n",
            ),
            (
                "tileset\\durotar\\DurotarDirt_s.BLP",
                "tileset/durotar/durotardirt_s_n",
            ),
            (
                "tileset/durotar/durotardirt@cc.blp",
                "tileset/durotar/durotardirt_n",
            ),
        ] {
            assert_eq!(normal_stem(raw).as_deref(), Some(stem), "{raw}");
        }
        assert_eq!(normal_stem("creature/wolf/wolf.m2"), None);
    }

    /// A PNG decodes to a full RGBA chain; BLP and TGA bytes are not sniffed as one.
    #[test]
    fn a_png_decodes_to_a_full_rgba_chain_and_nothing_else_sniffs() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 4, image::Rgba([10, 20, 30, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(is_png(&png));
        let chain = png_chain(&png).expect("a PNG decodes");
        assert_eq!((chain.width, chain.height), (8, 4));
        assert_eq!(chain.texels, BlpTexels::Rgba8Unorm);
        assert_eq!(chain.mips.len(), full_mip_count(8, 4));
        assert_eq!(&chain.mips[0][..4], &[10, 20, 30, 255]);
        assert_eq!(chain.mips.last().unwrap().len(), 4, "the chain ends at 1x1");
        assert_eq!(
            &chain.mips.last().unwrap()[..],
            &[10, 20, 30, 255],
            "a solid colour survives every halving"
        );
        for (bytes, what) in [(&b"BLP2xxxx"[..], "BLP"), (&[0u8; 18][..], "TGA")] {
            assert!(!is_png(bytes), "{what}");
            assert!(png_chain(bytes).is_none(), "{what}");
        }
    }
}
