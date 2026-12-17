// SPDX-License-Identifier: GPL-3.0-or-later
//! The native subset console scripts may call (PLAN-S6 §5.1, §0.1).
//!
//! Rows copied verbatim from ViceHook's `src/native_table.inc` at the pin
//! (commit `61ea9b7`, git blob `89cfd803febe46966c3ea9f2d03be8c18bde5d81`):
//! `{id, name, params, ret, confidence}`. That table is generated from the
//! GTA VI NativeDB (ScriptHook VI, commit `505c54a`) and is licensed
//! CC BY 4.0 (attribution: ScriptHook VI NativeDB contributors, through
//! ViceHook's `NOTICE.md`); see DEPENDENCIES.md.
//!
//! The list is exactly the §0.1 allowlist, plus one row that is present
//! only so the confidence rule is exercised end to end:
//! `_SET_WEATHER_TYPE_FROZEN` (`guide`) is in the table but **not usable**
//! (§5.1). `natives_match_pinned_table` checks every row against the pinned
//! file; a gate in `crates/mbench/tests/gates.rs` checks the name set.
//!
//! Param letters: `i` int, `h` hash, `f` float, `b` bool, `e` entity,
//! `v` vector3. Return letters are the same, empty for none.

/// One row of the pinned native table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeRow {
    pub id: u64,
    pub name: &'static str,
    pub params: &'static str,
    pub ret: &'static str,
    pub confidence: &'static str,
}

impl NativeRow {
    /// §5.1: only these confidence levels may be called from a script.
    pub fn usable(&self) -> bool {
        USABLE_CONFIDENCE.contains(&self.confidence)
    }

    /// The row as it appears in `native_table.inc`.
    pub fn table_line(&self) -> String {
        format!("{{0x{:016X}ull, \"{}\", \"{}\", \"{}\", \"{}\"}},", self.id, self.name, self.params, self.ret, self.confidence)
    }
}

/// §5.1 usable confidence levels.
pub const USABLE_CONFIDENCE: &[&str] = &["verified-high", "verified-medium", "corroborated"];

/// SHA-256 of `src/native_table.inc` at the pin (S6-0 build record, `FILE C`
/// line; 497,178 bytes, 6,829 rows plus one header comment).
pub const NATIVE_TABLE_SHA256: &str = "f66414ad95ddabb88dffd86f3a2326a7ef7761f800a2011c3941e62e0831400c";

macro_rules! row {
    ($id:literal, $name:literal, $p:literal, $r:literal, $c:literal) => {
        NativeRow { id: $id, name: $name, params: $p, ret: $r, confidence: $c }
    };
}

/// The committed subset, sorted by name as in the table.
pub const NATIVES: &[NativeRow] = &[
    row!(0x6256DACF8290A709, "ADD_EXPLOSION", "vifbbf", "", "corroborated"),
    row!(0x9001C33C7F5C670E, "CLEAR_OVERRIDE_WEATHER", "", "", "corroborated"),
    row!(0xECE1B51627A201A3, "CLEAR_WEATHER_TYPE_PERSIST", "", "", "corroborated"),
    row!(0x15B993B9A8320786, "CREATE_CAMERA", "hb", "i", "corroborated"),
    row!(0xD81D29F467466460, "CREATE_CAMERA_WITH_PARAMS", "hvvfbi", "i", "corroborated"),
    row!(0x2802AEBAB1981F49, "DESTROY_CAM", "ib", "", "corroborated"),
    row!(0xAEF05F7FC9624A4D, "FORCE_LIGHTNING_FLASH", "", "", "corroborated"),
    row!(0xD560FCBB94ED0EE3, "GET_CAM_COORD", "i", "v", "corroborated"),
    row!(0xF594F09F7EFE2CD5, "GET_CAM_FOV", "i", "f", "corroborated"),
    row!(0xDAB18776640694A8, "GET_CAM_ROT", "ii", "v", "corroborated"),
    row!(0x6C660BB25792A0F9, "GET_ENTITY_COORDS", "eb", "v", "verified-medium"),
    row!(0x13D4BE90ACAD1FDA, "GET_FINAL_RENDERED_CAM_COORD", "", "v", "corroborated"),
    row!(0xE1AF7095FB508868, "GET_FINAL_RENDERED_CAM_FOV", "", "f", "corroborated"),
    row!(0x030EFF3E882056A7, "GET_FRAME_COUNT", "", "i", "corroborated"),
    row!(0x582C0998B0981713, "GET_GAME_TIMER", "", "i", "verified-high"),
    row!(0x4F1ED7B7E7660CD7, "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS", "ev", "v", "verified-high"),
    row!(0x55E842D4A87070E3, "IS_CAM_INTERPOLATING", "i", "b", "corroborated"),
    row!(0x6D40C881B2E5A6F3, "PAUSE_CLOCK", "bb", "", "corroborated"),
    row!(0xE3C5BF3D6B74C6CB, "POINT_CAM_AT_COORD", "iv", "", "corroborated"),
    row!(0x1B6BD1B0CCD7EE98, "RENDER_SCRIPT_CAMS", "bbibbi", "", "corroborated"),
    row!(0x9EC7FF3778D6A435, "SET_CAM_ACTIVE", "ib", "", "corroborated"),
    row!(0x783E537074EA51D6, "SET_CAM_ACTIVE_WITH_INTERP", "iiiii", "", "corroborated"),
    row!(0x611B6219061182BE, "SET_CAM_COORD", "ivb", "", "corroborated"),
    row!(0x77262BD6D89991A6, "SET_CAM_FOV", "if", "", "corroborated"),
    row!(0xF52878E69C20597E, "SET_CAM_ROT", "ivib", "", "corroborated"),
    row!(0x04D21127C5AD3A60, "SET_CLOCK_TIME", "iiib", "", "verified-high"),
    row!(0x3BD903475A3C78C9, "SET_ENTITY_INVINCIBLE", "eb", "", "verified-medium"),
    row!(0x11DC91E6D75B42D3, "SET_MAX_WANTED_LEVEL", "i", "", "verified-high"),
    row!(0x01F6A4A5A6E8B0E5, "SET_WEATHER_TYPE", "hbbbfbb", "", "verified-high"),
    row!(0x247EEB5028B53208, "_SET_WEATHER_TYPE_FROZEN", "b", "", "guide"),
];

/// Exact (case-sensitive) lookup by name.
pub fn by_name(name: &str) -> Option<&'static NativeRow> {
    NATIVES.iter().find(|r| r.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_shape() {
        assert_eq!(NATIVES.len(), 30);
        for w in NATIVES.windows(2) {
            assert!(w[0].name < w[1].name, "sorted: {} {}", w[0].name, w[1].name);
        }
        for r in NATIVES {
            assert!(r.params.bytes().all(|c| b"ihfbev".contains(&c)), "{}", r.name);
            assert!(r.ret.len() <= 1 && r.ret.bytes().all(|c| b"ihfbev".contains(&c)), "{}", r.name);
        }
        let unusable: Vec<&str> = NATIVES.iter().filter(|r| !r.usable()).map(|r| r.name).collect();
        assert_eq!(unusable, ["_SET_WEATHER_TYPE_FROZEN"]);
        assert_eq!(by_name("GET_FRAME_COUNT").unwrap().table_line(), "{0x030EFF3E882056A7ull, \"GET_FRAME_COUNT\", \"\", \"i\", \"corroborated\"},");
        assert!(by_name("get_frame_count").is_none());
    }
}
