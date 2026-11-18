//! The fork's enhancement switches (`docs/METHOD.md`, "This is a fork"). Each is an environment
//! variable read once and off when unset, so a default run draws the reference's frame. They are
//! not CVars: benilla's CVar table is the 1.12.1 surface every addon reads.

use std::sync::OnceLock;

fn on(cell: &'static OnceLock<bool>, var: &str) -> bool {
    *cell.get_or_init(|| std::env::var(var).is_ok_and(|v| v != "0" && !v.is_empty()))
}

/// `WOW_ENH_A2C=1`: alpha-tested batches hand multisampling a coverage mask in place of a hard
/// discard, so cutout edges (leaves, grass, fences) are anti-aliased like geometry edges. The
/// reference tests alpha per pixel (ALPHAREF), which multisampling cannot smooth. Inert at one
/// sample.
pub fn cutout_coverage() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_A2C")
}
