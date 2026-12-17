// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-5b.1 (D9 as amended by SECV15B1-1/-2/-3): every manifest row's cell
//! layout equals the pinned ViceHook `native_table.inc` row, matched by id,
//! with exactly one documented exception; and the console-script allowlist
//! still refuses the new native names (S6).
//!
//! The rows below are a test-only copy of the pinned table lines (they are
//! never added to `crates/mbench-vicehook/src/natives.rs`, the S6 script
//! allowlist). With `MBENCH_VICEHOOK_SRC` set, the test re-reads the pinned
//! file and requires every line verbatim ("Matched"); an always-run
//! assertion pins the SHA-256 of the committed lines.

use mbench_pack::manifest::{self, ArgShape, Manifest, Returns};

/// Verbatim lines of the pinned `src/native_table.inc` (ViceHook 61ea9b7,
/// `NATIVE_TABLE_BLOB` 89cfd803...), one per manifest id, sorted by id.
/// V1-8 (SECMO-2): six rows added for the motion Director natives
/// (SET_CAM_ACTIVE's row was already here as the `cam_active` plan native).
/// MO-3 (SECMO3-1): eight rows for the density natives, the cap (one row for
/// `density_cap` and `density_cap_restore`), the clock minutes, the weather
/// readback and its release. R20 S3a (SECST-3): four rows for the vehicle
/// teardown natives (mission entity, exists, the two deletes). R26 S8: four
/// rows for the crowd count (the item set create, size, destroy and the
/// entities-near-point query, whose id the `crowd` carrier shares).
const PINNED_ROWS: [&str; 84] = [
    r#"{0x01F6A4A5A6E8B0E5ull, "SET_WEATHER_TYPE", "hbbbfbb", "", "verified-high"},"#,
    r#"{0x030EFF3E882056A7ull, "GET_FRAME_COUNT", "", "i", "corroborated"},"#,
    r#"{0x03D84ECC9F9C8B14ull, "SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", "f", "", "corroborated"},"#,
    r#"{0x04D21127C5AD3A60ull, "SET_CLOCK_TIME", "iiib", "", "verified-high"},"#,
    r#"{0x0519E1F7069E8439ull, "GET_NUMBER_OF_FIRES_IN_RANGE", "vf", "i", "corroborated"},"#,
    r#"{0x077EC09603F21411ull, "_0x077EC09603F21411", "ib", "", "unnamed"},"#,
    r#"{0x09D5557CAEFDE2C9ull, "GET_NEXT_WEATHER_TYPE_HASH_NAME", "", "h", "corroborated"},"#,
    r#"{0x11DC91E6D75B42D3ull, "SET_MAX_WANTED_LEVEL", "i", "", "verified-high"},"#,
    r#"{0x13D4BE90ACAD1FDAull, "GET_FINAL_RENDERED_CAM_COORD", "", "v", "corroborated"},"#,
    r#"{0x15882A4EC477D569ull, "CLEAR_AREA", "vfi", "", "corroborated"},"#,
    r#"{0x158C3F087DC97878ull, "GET_ENTITY_HEALTH", "e", "i", "verified-high"},"#,
    r#"{0x15B993B9A8320786ull, "CREATE_CAMERA", "hb", "i", "corroborated"},"#,
    r#"{0x18AFB44582A4E077ull, "IS_ENTITY_DEAD", "e", "b", "corroborated"},"#,
    r#"{0x1B6BD1B0CCD7EE98ull, "RENDER_SCRIPT_CAMS", "bbibbi", "", "corroborated"},"#,
    r#"{0x1B6C104179335083ull, "CLEAR_FOCUS", "", "", "corroborated"},"#,
    r#"{0x1D4867B52FB3052Eull, "GET_MAX_WANTED_LEVEL", "", "i", "corroborated"},"#,
    r#"{0x1DF591DA54F2AAC0ull, "_SET_AMBIENT_PED_DENSITY_MULTIPLIER_THIS_FRAME", "f", "", "guide"},"#,
    r#"{0x20E10293D13ADD21ull, "SET_PED_DENSITY_MULTIPLIER_THIS_FRAME", "f", "", "inferred-medium"},"#,
    r#"{0x23FB56602FF3D27Dull, "SET_WIND_SPEED", "f", "", "corroborated"},"#,
    r#"{0x247EEB5028B53208ull, "_SET_WEATHER_TYPE_FROZEN", "b", "", "guide"},"#,
    r#"{0x2802AEBAB1981F49ull, "DESTROY_CAM", "ib", "", "corroborated"},"#,
    r#"{0x294E68AB82610485ull, "FREEZE_ENTITY_POSITION", "eb", "", "corroborated"},"#,
    r#"{0x3AC92C60BBEA0759ull, "IS_CAM_RENDERING", "i", "b", "corroborated"},"#,
    r#"{0x3BD903475A3C78C9ull, "SET_ENTITY_INVINCIBLE", "eb", "", "verified-medium"},"#,
    r#"{0x3BF3E1677C6F8AE2ull, "STOP_ENTITY_FIRE", "ebb", "", "corroborated"},"#,
    r#"{0x3D4E6E6637D30DF7ull, "GET_CLOCK_HOURS", "", "i", "verified-high"},"#,
    r#"{0x42BDE8F724C70DB8ull, "STOP_FIRE_IN_RANGE", "vf", "", "corroborated"},"#,
    r#"{0x42E65B68B32C7387ull, "DELETE_ENTITY", "a", "", "corroborated"},"#,
    r#"{0x47DC2440B1E9DDCEull, "GET_CLOCK_MINUTES", "", "i", "verified-high"},"#,
    r#"{0x4C80A64DFE011982ull, "IS_PED_ON_FOOT", "e", "b", "corroborated"},"#,
    r#"{0x53BB98DC221A3EDAull, "IS_ENTITY_IN_WATER", "e", "b", "corroborated"},"#,
    r#"{0x53E25C7ADC65CCAEull, "SET_ENTITY_COORDS_NO_OFFSET", "evbbbf", "", "corroborated"},"#,
    r#"{0x5500241FDEFFE663ull, "_0x5500241FDEFFE663", "f", "", "unnamed"},"#,
    r#"{0x582C0998B0981713ull, "GET_GAME_TIMER", "", "i", "verified-high"},"#,
    r#"{0x5BB297DD3B238BE7ull, "START_ENTITY_FIRE", "efii", "", "corroborated"},"#,
    r#"{0x5E3FC76785AA9EBCull, "SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME", "f", "", "corroborated"},"#,
    r#"{0x60ED09180606D50Bull, "SET_VEHICLE_FORWARD_SPEED", "efb", "", "corroborated"},"#,
    r#"{0x611B6219061182BEull, "SET_CAM_COORD", "ivb", "", "corroborated"},"#,
    r#"{0x61E3F9C208A4F29Dull, "SET_PED_INTO_VEHICLE", "eei", "", "corroborated"},"#,
    r#"{0x6256DACF8290A709ull, "ADD_EXPLOSION", "vifbbf", "", "corroborated"},"#,
    r#"{0x63C1863CA574FEE6ull, "NEW_LOAD_SCENE_STOP", "", "", "inferred-high"},"#,
    r#"{0x6471F11FF69D8A77ull, "PLAYER_PED_ID", "", "e", "verified-medium"},"#,
    r#"{0x6C660BB25792A0F9ull, "GET_ENTITY_COORDS", "eb", "v", "verified-medium"},"#,
    r#"{0x6D40C881B2E5A6F3ull, "PAUSE_CLOCK", "bb", "", "corroborated"},"#,
    r#"{0x6D738559B1B46693ull, "CLEAR_PLAYER_WANTED_LEVEL", "e", "", "verified-medium"},"#,
    r#"{0x6F1E15F3E06E2BBBull, "SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", "f", "", "corroborated"},"#,
    r#"{0x73B58F071DF56F62ull, "DELETE_VEHICLE", "a", "", "corroborated"},"#,
    r#"{0x77262BD6D89991A6ull, "SET_CAM_FOV", "if", "", "corroborated"},"#,
    r#"{0x8173B594DC070A03ull, "GET_PED_NEARBY_PEDS", "eai", "", "corroborated"},"#,
    r#"{0x834CDF67555CB075ull, "CLEAR_PED_TASKS_IMMEDIATELY", "ebb", "", "corroborated"},"#,
    r#"{0xC090DDB8AFB2AB20ull, "TASK_LEAVE_ANY_VEHICLE", "eii", "", "corroborated"},"#,
    r#"{0x904F5A6D023F2080ull, "ATTACH_CAM_TO_ENTITY", "ievb", "", "corroborated"},"#,
    r#"{0xE3C5BF3D6B74C6CBull, "POINT_CAM_AT_COORD", "iv", "", "corroborated"},"#,
    r#"{0xAB6883F352096D4Dull, "SET_CURRENT_PED_WEAPON", "ehbibbi", "", "corroborated"},"#,
    r#"{0x89B028FBEAC52BA8ull, "DOES_CAM_EXIST", "i", "b", "corroborated"},"#,
    r#"{0x8F49AC9944BF22DDull, "GET_PED_IN_VEHICLE_SEAT", "ei", "e", "corroborated"},"#,
    r#"{0x9001C33C7F5C670Eull, "CLEAR_OVERRIDE_WEATHER", "", "", "corroborated"},"#,
    r#"{0x91692E90E3664484ull, "SET_ENTITY_VELOCITY", "ev", "", "corroborated"},"#,
    r#"{0x99BABF1DDA091077ull, "SET_FOCUS_POS_AND_VEL", "vv", "", "corroborated"},"#,
    r#"{0x9D5FCC36F5C8DF0Eull, "REQUEST_COLLISION_AT_COORD", "v", "", "corroborated"},"#,
    r#"{0x9DB903CF05D701C5ull, "REQUEST_MODEL", "hb", "", "corroborated"},"#,
    r#"{0x9EC7FF3778D6A435ull, "SET_CAM_ACTIVE", "ib", "", "corroborated"},"#,
    r#"{0xAD4630A3414E9FF6ull, "HAS_COLLISION_LOADED_AROUND_ENTITY", "e", "b", "corroborated"},"#,
    r#"{0xAF7AB7A9697D509Full, "SET_TIME_SCALE", "f", "", "corroborated"},"#,
    r#"{0xBA3B9AE430D463F9ull, "SET_ENTITY_HEADING", "ef", "", "corroborated"},"#,
    r#"{0xC729E2B501205689ull, "SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", "f", "", "corroborated"},"#,
    r#"{0xD1F0E9882BD42914ull, "DOES_ENTITY_EXIST", "e", "b", "corroborated"},"#,
    r#"{0xD86446245C11B5F8ull, "IS_PED_IN_VEHICLE", "eebbb", "b", "corroborated"},"#,
    r#"{0xE2DA35F466854298ull, "IS_PED_IN_ANY_VEHICLE", "ebbb", "b", "corroborated"},"#,
    r#"{0xE51744387071BD00ull, "_0xE51744387071BD00", "b", "", "unnamed"},"#,
    r#"{0xECE1B51627A201A3ull, "CLEAR_WEATHER_TYPE_PERSIST", "", "", "corroborated"},"#,
    r#"{0xF52878E69C20597Eull, "SET_CAM_ROT", "ivib", "", "corroborated"},"#,
    r#"{0xF6740262543ACD06ull, "GET_PLAYER_WANTED_LEVEL", "e", "i", "verified-medium"},"#,
    r#"{0xF6BAC47309907DF6ull, "SET_ENTITY_COLLISION", "ebbb", "", "corroborated"},"#,
    r#"{0xF7D1A79123E63D77ull, "SET_ENTITY_AS_MISSION_ENTITY", "ebb", "", "corroborated"},"#,
    r#"{0xF9F5FD94F97BC258ull, "SET_ENTITY_COORDS", "evbbbbf", "", "verified-medium"},"#,
    r#"{0xFBAFC777947C9E81ull, "START_SCRIPT_FIRE", "vfafi", "i", "corroborated"},"#,
    r#"{0x389F90D37989AB34ull, "SHOOT_SINGLE_BULLET_BETWEEN_COORDS", "vvibhebfb", "", "corroborated"},"#,
    r#"{0xB0E190742894A84Bull, "TASK_GO_STRAIGHT_TO_COORD", "effffaiaffi", "", "corroborated"},"#,
    r#"{0xCCDFF9A55E50E9F7ull, "CREATE_ITEMSET", "b", "i", "corroborated"},"#,
    r#"{0xEFAB646D8ED43960ull, "DESTROY_ITEMSET", "i", "", "corroborated"},"#,
    r#"{0x539FE756AA0D1C8Aull, "GET_ITEMSET_SIZE", "i", "i", "corroborated"},"#,
    r#"{0xF9ACE1E1A64A83B4ull, "_GET_ENTITIES_NEAR_POINT", "vfii", "i", "guide"},"#,    r#"{0xFE1F80AD8D9CCCDAull, "SET_VEHICLE_ON_GROUND_PROPERLY", "ebib", "b", "corroborated"},"#,
];

/// SHA-256 of `PINNED_ROWS.join("\n")`.
const PINNED_ROWS_SHA256: &str = "f353583d15ac6211db08fefaf93bbe2c65d3a94cd71f9dc5a25bdd741920b682";

/// The one documented exception (SECV15B1-2): (action, arg index, exact
/// arg text, pinned letter). `fire` arg 2 (plan cell 3) is the
/// `START_SCRIPT_FIRE` string pointer, pinned to null as `i32 0 0`.
/// G3: `walk` args 5 and 7 (TASK_GO_STRAIGHT_TO_COORD's two `Any` cells: the
/// timeout in ms and a pinned 0) are `i32` cells on pinned `a` letters.
const EXCEPTIONS: [(&str, usize, &str, char); 3] = [("fire", 2, "i32 0 0", 'a'), ("walk", 5, "i32 20000 60000", 'a'), ("walk", 7, "i32 0 0", 'a')];

/// R20 S3a (SECST-1, -10): (action, n): only the first `n` args of the row
/// are pushed to its native; the rest are a Director-owned tail that never
/// reaches a native (`spawn_vehicle`: the spawn pose, cells 2..4, for the
/// pinned ViceHook `spawnVehicle` export; the record is never issued).
const POSE_TAIL: [(&str, usize); 1] = [("spawn_vehicle", 2)];

/// R21 S4a/S4b (SECDR-4): carrier records that are never issued as a native
/// and push no arg (their cells are Director-read data: the vehicle mode,
/// the route points); the id must still have a pinned row (nativeExists and
/// the armed call set see it), but no letter is compared.
/// R26 S8: the `crowd` carrier (no cells at all).
const CARRIERS: [&str; 3] = ["seat_vehicle", "drive_point", "crowd"];

struct Row {
    id: u64,
    params: String,
    ret: String,
}

fn parse_row(l: &str) -> Row {
    let t = l.trim().trim_start_matches('{').trim_end_matches("},");
    let f: Vec<&str> = t.split(", ").collect();
    assert_eq!(f.len(), 5, "{l}");
    let id = u64::from_str_radix(f[0].trim_start_matches("0x").trim_end_matches("ull"), 16).unwrap();
    Row { id, params: f[2].trim_matches('"').to_string(), ret: f[3].trim_matches('"').to_string() }
}

fn letter(m: &Manifest, a: ArgShape) -> Result<char, String> {
    Ok(match a {
        ArgShape::Entity(_) => 'e',
        ArgShape::V3(_) => 'v',
        ArgShape::F32 { .. } | ArgShape::Rad => 'f',
        ArgShape::I32 { .. } => 'i',
        ArgShape::Bool => 'b',
        // MO-4 (SECMO4-5): the explosion tag enum pushes the tag number (an int).
        ArgShape::Enum(l) if m.lists[l as usize].name == mbench_pack::manifest::ZERO_KEY_LIST => 'i',
        ArgShape::Enum(_) | ArgShape::Model(_) => 'h',
        ArgShape::Handle(k) if m.handles[k as usize].name == "camera" => 'i',
        // R26 S8: the Director's item set handle (an int).
        ArgShape::Handle(k) if m.handles[k as usize].name == "itemset" => 'i',
        ArgShape::Buffer(_) => 'a',
        other => return Err(format!("no ViceHook letter for {other:?}")),
    })
}

fn ret_letters(m: &Manifest, r: Returns) -> Result<&'static str, String> {
    Ok(match r {
        Returns::None => "",
        Returns::I32 => "i",
        Returns::V3 => "v",
        Returns::Entity(_) => "e",
        Returns::Bool => "b",
        Returns::Hash => "h",
        // R26 S8: CREATE_ITEMSET returns the item set as an int.
        Returns::Handle(k) if m.handles[k as usize].name == "itemset" => "i",
        Returns::Handle(_) => return Err("a 1-cell handle return has no pinned row".into()),
    })
}

/// The parity check over every `[[native]]` and `[[director_native]]`
/// (disputed included), by id.
fn parity(m: &Manifest, rows: &[&str], exceptions: &[(&str, usize, &str, char)]) -> Result<(), String> {
    let rows: Vec<Row> = rows.iter().map(|l| parse_row(l)).collect();
    let mut used = vec![0usize; exceptions.len()];
    let mut tails = [0usize; POSE_TAIL.len()];
    let mut all: Vec<(&str, u64, &[ArgShape], Returns)> = m.natives.iter().map(|e| (e.action.as_str(), e.native_id, e.args.as_slice(), e.returns)).collect();
    all.extend(m.director.iter().map(|d| (d.action.as_str(), d.native_id, d.args.as_slice(), d.returns)));
    for (action, id, args, returns) in all {
        let args = match POSE_TAIL.iter().position(|(a, _)| *a == action) {
            Some(t) if m.natives.iter().any(|e| e.action == action) => {
                tails[t] += 1;
                &args[..POSE_TAIL[t].1.min(args.len())]
            }
            _ => args,
        };
        let row = rows.iter().find(|r| r.id == id).ok_or(format!("{action}: no pinned row for {id:016x}"))?;
        if CARRIERS.contains(&action) && m.natives.iter().any(|e| e.action == action) {
            continue;
        }
        let mut got = String::new();
        for (i, a) in args.iter().enumerate() {
            let mut l = letter(m, *a)?;
            let pinned = row.params.chars().nth(got.len());
            if let Some(x) = exceptions.iter().position(|(ea, ei, _, el)| *ea == action && *ei == i && pinned == Some(*el)) {
                let text = m.shape_text(&manifest::Entry { args: vec![*a], ..m.natives.iter().find(|e| e.action == action).cloned().ok_or("exception on a non-plan native")? });
                if text != exceptions[x].2 {
                    return Err(format!("{action} arg {i}: exception shape {text:?} is not {:?}", exceptions[x].2));
                }
                used[x] += 1;
                l = exceptions[x].3;
            }
            got.push(l);
        }
        if got != row.params {
            return Err(format!("{action}: letters {got:?} != pinned {:?}", row.params));
        }
        let r = ret_letters(m, returns)?;
        if r != row.ret {
            return Err(format!("{action}: return {r:?} != pinned {:?}", row.ret));
        }
    }
    if used.iter().any(|&n| n != 1) {
        return Err(format!("each exception must be used exactly once: {used:?}"));
    }
    if tails.iter().any(|&n| n != 1) {
        return Err(format!("each pose tail must be used exactly once: {tails:?}"));
    }
    Ok(())
}

/// SECV15B1-3: golden shape assertions next to the letter map.
fn goldens(m: &Manifest) -> Result<(), String> {
    let text = |a: &str| -> Vec<String> {
        let e = m.entry(a).unwrap();
        e.args.iter().map(|x| m.shape_text(&manifest::Entry { args: vec![*x], ..e.clone() })).collect()
    };
    for a in ["cam_coord", "cam_rot", "cam_fov", "cam_active"] {
        if text(a)[0] != "handle camera" {
            return Err(format!("{a}: cell 0 is not handle camera"));
        }
    }
    let d = m.director_native("cam_destroy").unwrap().1;
    if !matches!(d.args[0], ArgShape::Handle(k) if m.handles[k as usize].name == "camera") {
        return Err("cam_destroy: cell 0 is not handle camera".into());
    }
    if text("cam_rot")[1] != "v3 rot" {
        return Err("cam_rot does not use v3 rot".into());
    }
    if text("heading")[1] != "rad" {
        return Err("heading does not use rad".into());
    }
    for e in &m.natives {
        for x in &e.args {
            if let ArgShape::V3(dm) = x {
                if (e.action == "cam_rot") != (manifest::V3_DOMAINS[*dm as usize].name == "rot") {
                    return Err(format!("{}: v3 domain", e.action));
                }
            }
            // R20 S3a: the spawn pose's heading (Director-owned tail, never pushed).
            if *x == ArgShape::Rad && e.action != "heading" && e.action != "spawn_vehicle" {
                return Err(format!("{}: rad outside heading", e.action));
            }
        }
    }
    // V1-8 (SECMO-1): a Director v3 is world, except focus_set's velocity
    // (arg 1), which is in the named vel domain; never rad. R21 S4b
    // (SECDR-8, SECST-5): veh_velocity's arg 1 is in carvel, veh_heading's
    // arg 1 is the rad heading (as the plan's heading row).
    for d in &m.director {
        for (i, x) in d.args.iter().enumerate() {
            let vel_arg = d.action == "focus_set" && i == 1;
            let carvel_arg = d.action == "veh_velocity" && i == 1;
            // R23 find 1: ped_heading's arg 1 is the unseat fallback's rad heading.
            let rad_arg = matches!(d.action.as_str(), "veh_heading" | "ped_heading") && i == 1;
            let ok = match x {
                ArgShape::V3(dm) => (!vel_arg && !carvel_arg && *dm == manifest::V3_WORLD) || (vel_arg && *dm == manifest::V3_VEL) || (carvel_arg && *dm == manifest::V3_CARVEL),
                ArgShape::Rad => rad_arg,
                _ => !vel_arg && !carvel_arg && !rad_arg,
            };
            if !ok {
                return Err(format!("{}: director v3 must be world (focus_set velocity: vel; veh_velocity: carvel), rad only for veh_heading and ped_heading", d.action));
            }
        }
    }
    Ok(())
}

fn with(from: &str, to: &str) -> Manifest {
    let t = manifest::MANIFEST_TOML.replacen(from, to, 1);
    assert_ne!(t, manifest::MANIFEST_TOML, "{from}");
    Manifest::parse(&t).unwrap()
}

#[test]
fn v15b1_manifest_matches_pinned_layout() {
    let m = manifest::builtin();
    // The committed row lines are pinned.
    let h = mbench_vicehook::pin::hex(&mbench_vicehook::script::sha256(PINNED_ROWS.join("\n").as_bytes()));
    assert_eq!(h, PINNED_ROWS_SHA256, "PINNED_ROWS changed");
    assert_eq!(parity(m, &PINNED_ROWS, &EXCEPTIONS), Ok(()));
    assert_eq!(goldens(m), Ok(()));
    // SECV15B1-2 negatives: a missing row, a changed fire arg 2, an unused exception.
    let missing: Vec<&str> = PINNED_ROWS.iter().copied().filter(|l| !l.contains("\"SET_ENTITY_HEADING\"")).collect();
    assert!(parity(m, &missing, &EXCEPTIONS).is_err(), "a missing row fails");
    let fire25 = with("args = [\"v3 world\", \"f32 0 0\", \"i32 0 0\", \"f32 1 1\", \"i32 0 0\"]", "args = [\"v3 world\", \"f32 0 0\", \"i32 0 25\", \"f32 1 1\", \"i32 0 0\"]");
    assert!(parity(&fire25, &PINNED_ROWS, &EXCEPTIONS).is_err(), "fire arg 2 i32 0 25 fails");
    let extra = [EXCEPTIONS[0], EXCEPTIONS[1], EXCEPTIONS[2], ("explosion", 1, "enum explosion_tag", 'a')];
    assert!(parity(m, &PINNED_ROWS, &extra).is_err(), "an unused exception fails");
    let teleport_bool = with("args = [\"entity player\", \"v3 world\", \"bool\", \"bool\", \"bool\", \"bool\", \"f32 -1 0\"]", "args = [\"entity player\", \"v3 world\", \"bool\", \"bool\", \"bool\", \"bool\", \"bool\"]");
    assert!(parity(&teleport_bool, &PINNED_ROWS, &EXCEPTIONS).is_err(), "a mis-kinded cell fails");
    // SECV15B1-3 negatives.
    let coord_i32 = with("args = [\"handle camera\", \"v3 world\", \"bool\"]", "args = [\"i32 0 0\", \"v3 world\", \"bool\"]");
    assert!(goldens(&coord_i32).is_err(), "cam_coord cell 0 i32");
    let rot_world = with("args = [\"handle camera\", \"v3 rot\", \"i32 0 2\", \"bool\"]", "args = [\"handle camera\", \"v3 world\", \"i32 0 2\", \"bool\"]");
    assert!(goldens(&rot_world).is_err(), "cam_rot v3 world");
    let fov_rad = with("args = [\"handle camera\", \"f32 5 130\"]", "args = [\"handle camera\", \"rad\"]");
    assert!(goldens(&fov_rad).is_err(), "cam_fov rad");
    // V1-8 (SECMO-1): the focus velocity must be vel, the focus position world.
    let vel_world = with("args = [\"v3 world\", \"v3 vel\"]", "args = [\"v3 world\", \"v3 world\"]");
    assert!(goldens(&vel_world).is_err(), "focus_set velocity in world");
    let pos_vel = with("args = [\"v3 world\", \"v3 vel\"]", "args = [\"v3 vel\", \"v3 vel\"]");
    assert!(goldens(&pos_vel).is_err(), "focus_set position in vel");
    // MO-3 (SECMO3-1): a one-bit change of any new MO-3 id fails the parity (stop condition).
    for id in ["0x6F1E15F3E06E2BBB", "0xC729E2B501205689", "0x5E3FC76785AA9EBC", "0x1DF591DA54F2AAC0", "0x5500241FDEFFE663", "0x47DC2440B1E9DDCE", "0x09D5557CAEFDE2C9", "0xECE1B51627A201A3"] {
        let last = u8::from_str_radix(&id[17..], 16).unwrap() ^ 1;
        let flipped = format!("{}{last:X}", &id[..17]);
        let mm = with(&format!("id = \"{id}\""), &format!("id = \"{flipped}\""));
        assert!(parity(&mm, &PINNED_ROWS, &EXCEPTIONS).is_err(), "{id}: a one-bit id change must fail the parity");
    }
    // MO-3: the weather readback must return the pinned hash letter.
    let wx_i32 = with("returns = \"hash\"", "returns = \"i32\"");
    assert!(parity(&wx_i32, &PINNED_ROWS, &EXCEPTIONS).is_err(), "weather_next returning i32 fails");
    // SECV15B1-1: with the pinned source, every committed line is in the pinned file verbatim.
    match std::env::var_os("MBENCH_VICEHOOK_SRC") {
        Some(dir) => {
            let t = std::fs::read_to_string(std::path::Path::new(&dir).join("src").join("native_table.inc")).expect("the pinned native_table.inc");
            let lines: Vec<&str> = t.lines().map(|l| l.trim_end_matches('\r')).collect();
            for r in PINNED_ROWS {
                assert_eq!(lines.iter().filter(|l| **l == r).count(), 1, "{r}");
            }
            eprintln!("v15b1 pinned rows: Matched ({} rows)", PINNED_ROWS.len());
        }
        None => eprintln!("v15b1 pinned rows: Skipped (MBENCH_VICEHOOK_SRC unset)"),
    }
}

/// SECV15B1-1: the parity rows are not script-callable natives.
#[test]
fn v15b1_script_refuses_set_entity_coords() {
    let body = "# lbench vh-script/1 id=t pin=61ea9b7 results-from=1\nSET_ENTITY_COORDS me $1 false false false false -1.0\n";
    let Err(e) = mbench_vicehook::script::check_test(body.as_bytes()) else { panic!("accepted") };
    assert_eq!((e.code, e.line), (mbench_vicehook::script::Code::CmdRefused, Some(2)));
    for n in ["SET_ENTITY_HEADING", "CLEAR_AREA", "START_SCRIPT_FIRE", "PLAYER_PED_ID"] {
        let b = format!("# lbench vh-script/1 id=t pin=61ea9b7 results-from=1\n{n}\n");
        assert_eq!(mbench_vicehook::script::check_test(b.as_bytes()).err().map(|e| e.code), Some(mbench_vicehook::script::Code::CmdRefused), "{n}");
    }
}
