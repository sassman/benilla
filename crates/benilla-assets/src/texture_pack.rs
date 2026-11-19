//! The fork's texture-pack override (`docs/ENHANCED_ASSETS.md`, "The override"): with
//! `WOW_ENH_TEXTURE_PACK=<dir>` set, a texture present under `<dir>` at its archive path loads in
//! place of the install's BLP — a BC7 KTX2 where the bake encoded one, else the PNG, so a
//! half-converted pack still serves whole. Every lookup here starts at
//! [`benilla_enhanced::texture_pack`], so an unset switch touches no filesystem and changes no
//! read.

use benilla_formats::{full_mip_count, BlpMipChain, BlpTexels};
use bevy::image::CompressedImageFormats;
use bevy::render::render_resource::TextureFormat;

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
    let (rel, bytes) = read_encoded_first(dir, &rel)?;
    // Every overridden read funnels through here, so one line proves a run used the pack without
    // a pixel diff; per-file hits stay at debug.
    static ANNOUNCED: std::sync::Once = std::sync::Once::new();
    ANNOUNCED.call_once(|| bevy::log::info!("texture pack: serving from {}", dir.display()));
    bevy::log::debug!("texture pack: {rel}");
    Some(bytes)
}

/// The pack file for the `.png`-keyed path `rel`: the baked `.ktx2` first, then the PNG, with the
/// path that answered, so the serve log names the real file.
fn read_encoded_first(dir: &std::path::Path, rel: &str) -> Option<(String, Vec<u8>)> {
    let ktx2 = format!("{}.ktx2", rel.strip_suffix(".png")?);
    if let Ok(bytes) = std::fs::read(dir.join(&ktx2)) {
        return Some((ktx2, bytes));
    }
    Some((rel.to_string(), std::fs::read(dir.join(rel)).ok()?))
}

/// [`pack_bytes`] decoded to a mip chain ([`pack_file_chain`]), for the synchronous chain reads.
pub(crate) fn pack_chain(name: &str) -> Option<BlpMipChain> {
    pack_file_chain(&pack_bytes(name)?)
}

/// The pack-relative stem of the generated material map beside `name`'s diffuse:
/// `scripts/enhance-textures/normals.py` writes the tangent normal as `<stem>_n.png` next to each
/// pack PNG, and `roughness.py` bakes roughness into its alpha (255 where none is).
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
    pack_file_chain(&read_encoded_first(dir, &format!("{stem}.png"))?.1)
}

/// The `mpq://` URL under which the pack serves `name`'s generated normal map, or `None`: the
/// switch off, `name` no texture, or no such map in the pack. The URL ends `.blp` so the BLP
/// loader takes it and [`pack_bytes`] maps it back to the `_n.png`; only the pack can answer it.
/// `name` is the diffuse's asset path without its source prefix, sampler marker and all.
pub fn pack_normal_url(name: &str) -> Option<String> {
    let dir = benilla_enhanced::texture_pack()?;
    let stem = normal_stem(name)?;
    (dir.join(format!("{stem}.ktx2")).is_file() || dir.join(format!("{stem}.png")).is_file())
        .then(|| format!("mpq://{stem}.blp"))
}

/// The PNG file signature; a BLP (`BLP2`) or TGA can never start with it.
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Whether `bytes` are a PNG file, by its signature.
pub(crate) fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&PNG_MAGIC)
}

/// The KTX2 file identifier; like PNG's, it collides with neither BLP2 nor TGA.
const KTX2_MAGIC: [u8; 12] = [
    0xab, b'K', b'T', b'X', b' ', b'2', b'0', 0xbb, b'\r', b'\n', 0x1a, b'\n',
];

/// Whether `bytes` are a KTX2 file, by its identifier.
pub(crate) fn is_ktx2(bytes: &[u8]) -> bool {
    bytes.starts_with(&KTX2_MAGIC)
}

/// Either pack encoding as the mip chain the BLP routes carry: [`ktx2_chain`] or [`png_chain`];
/// `None` for anything else, so archive BLP and TGA bytes pass by untouched.
pub(crate) fn pack_file_chain(bytes: &[u8]) -> Option<BlpMipChain> {
    ktx2_chain(bytes).or_else(|| png_chain(bytes))
}

/// A pack KTX2 as the mip chain the BLP routes carry: BC7 blocks with the file's own mip chain,
/// zstd supercompression unrolled by Bevy's parser. `is_srgb` is forced off whatever the file
/// tags: pack bytes are gamma-encoded and the engine never lets the GPU linearize albedo on
/// sample, same as every BLP upload. `None` for bytes that are not a KTX2, hold anything but
/// BC7, or will not parse.
pub(crate) fn ktx2_chain(bytes: &[u8]) -> Option<BlpMipChain> {
    if !is_ktx2(bytes) {
        return None;
    }
    let image = bevy::image::ktx2_buffer_to_image(bytes, CompressedImageFormats::BC, false)
        .inspect_err(|e| bevy::log::warn!("texture pack: KTX2 will not parse: {e}"))
        .ok()?;
    if image.texture_descriptor.format != TextureFormat::Bc7RgbaUnorm {
        bevy::log::warn!(
            "texture pack: KTX2 is {:?}, not BC7 — ignoring",
            image.texture_descriptor.format
        );
        return None;
    }
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return None;
    }
    let data = image.data?;
    // The data is the levels back to back, largest first; each level is whole 4x4 blocks.
    let mut mips = Vec::with_capacity(image.texture_descriptor.mip_level_count as usize);
    let mut at = 0usize;
    for level in 0..image.texture_descriptor.mip_level_count {
        let (w, h) = ((width >> level).max(1), (height >> level).max(1));
        let n = BlpTexels::Bc7.level_bytes(w, h);
        mips.push(data.get(at..at + n)?.to_vec());
        at += n;
    }
    Some(BlpMipChain {
        width,
        height,
        texels: BlpTexels::Bc7,
        mips,
    })
}

/// A pack PNG as the mip chain the BLP routes carry: RGBA8 pixels and a full chain of generated
/// levels, each halved from the one above. A PNG stores no mips, and a world texture sampled
/// without them would shimmer; triangle-filtered halving in gamma bytes stands in — the baked
/// KTX2 carries its own chain, filtered the same way, and outranks the PNG. `None` for bytes
/// that are not a PNG, or will not decode.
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

    /// The baked `.ktx2` outranks the `.png` beside it, and a pack without one still serves the
    /// PNG, so a half-converted pack works whole.
    #[test]
    fn the_baked_ktx2_outranks_the_png_beside_it() {
        let dir = std::env::temp_dir().join(format!("benilla-pack-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tex.png"), b"png bytes").unwrap();
        assert_eq!(
            read_encoded_first(&dir, "tex.png").unwrap(),
            ("tex.png".to_string(), b"png bytes".to_vec())
        );
        std::fs::write(dir.join("tex.ktx2"), b"ktx2 bytes").unwrap();
        assert_eq!(
            read_encoded_first(&dir, "tex.png").unwrap(),
            ("tex.ktx2".to_string(), b"ktx2 bytes".to_vec())
        );
        assert!(read_encoded_first(&dir, "missing.png").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A synthetic solid-colour 8x4, baked by the pack's own encoder (`bake.sh`'s ctt flags):
    /// BC7 KTX2, full mip chain, zstd supercompression.
    const SOLID_KTX2: &[u8] = include_bytes!("testdata/solid_8x4_bc7.ktx2");

    /// A pack KTX2 decodes to a full BC7 chain, Unorm whatever the file tags, and its blocks
    /// decode back to the baked colour; nothing else sniffs as one.
    #[test]
    fn a_ktx2_decodes_to_a_full_bc7_chain_and_nothing_else_sniffs() {
        assert!(is_ktx2(SOLID_KTX2));
        let chain = ktx2_chain(SOLID_KTX2).expect("the baked KTX2 decodes");
        assert_eq!((chain.width, chain.height), (8, 4));
        assert_eq!(chain.texels, BlpTexels::Bc7);
        assert_eq!(chain.mips.len(), full_mip_count(8, 4));
        assert_eq!(chain.mips[0].len(), BlpTexels::Bc7.level_bytes(8, 4));
        let rgba = chain.clone().into_rgba8();
        for (level, mip) in rgba.mips.iter().enumerate() {
            for px in mip.as_chunks::<4>().0 {
                for (got, want) in px.iter().zip(&[10u8, 20, 30, 255]) {
                    assert!(
                        got.abs_diff(*want) <= 8,
                        "level {level}: {got} is not {want} within a BC7 endpoint step"
                    );
                }
            }
        }
        assert!(pack_file_chain(SOLID_KTX2).is_some());
        for (bytes, what) in [
            (&b"BLP2xxxx"[..], "BLP"),
            (&[0u8; 18][..], "TGA"),
            (&PNG_MAGIC[..], "PNG"),
        ] {
            assert!(!is_ktx2(bytes), "{what}");
            assert!(ktx2_chain(bytes).is_none(), "{what}");
        }
        assert!(!is_png(SOLID_KTX2));
    }
}
