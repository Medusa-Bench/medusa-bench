// SPDX-License-Identifier: GPL-3.0-or-later
//! Script and log test cases shared by `crates/mbench-vicehook/tests/*.rs`
//! (library level) and `crates/mbench/tests/vh_s6b.rs` (CLI level, through
//! `#[path]`), so both run the identical S6-6 table and R1-15 check.
#![allow(dead_code)]

use mbench_vicehook::script::{self, Code, ScriptErr};

pub const H: &str = "# lbench vh-script/1 id=t pin=61ea9b7 results-from=1";

pub fn body(lines: &[&str]) -> Vec<u8> {
    let mut s = String::from(H);
    for l in lines {
        s.push('\n');
        s.push_str(l);
    }
    s.push('\n');
    s.into_bytes()
}

pub fn at(code: Code, line: usize) -> ScriptErr {
    ScriptErr { code, line: Some(line) }
}

pub fn hex(h: &[u8; 32]) -> String {
    mbench_vicehook::pin::hex(h)
}

/// Shared negative table (S6-6): (case, script bytes, expected refusal).
pub fn negative_table() -> Vec<(String, Vec<u8>, ScriptErr)> {
    let mut v: Vec<(String, Vec<u8>, ScriptErr)> = Vec::new();
    let mut add = |name: &str, b: Vec<u8>, e: ScriptErr| v.push((name.to_string(), b, e));
    for c in script::REFUSED_COMMANDS {
        add(&format!("refused {c}"), body(&[&format!("{c} x")]), at(Code::CmdRefused, 2));
        add(&format!("refused bare {c}"), body(&["wait 0", c]), at(Code::CmdRefused, 3));
    }
    add("refused CALL upper case", body(&["CALL 0x4F1ED7B7E7660CD7 me"]), at(Code::CmdRefused, 2));
    add("unknown native", body(&["GET_PLAYER_PED_SCRIPT_INDEX 0"]), at(Code::CmdRefused, 2));
    add("lower-case native", body(&["get_game_timer"]), at(Code::CmdRefused, 2));
    add("guide-confidence native", body(&["_SET_WEATHER_TYPE_FROZEN true"]), at(Code::CmdRefused, 2));
    add("README SET_CLOCK_TIME 12 0 0 (arity -1)", body(&["SET_CLOCK_TIME 12 0 0"]), at(Code::Arity, 2));
    add("arity +1", body(&["SET_CLOCK_TIME 12 0 0 false 1"]), at(Code::Arity, 2));
    add("veh", body(&["GET_ENTITY_COORDS veh false"]), at(Code::Arg, 2));
    add("null entity", body(&["GET_ENTITY_COORDS null false"]), at(Code::Arg, 2));
    add("raw entity a:b", body(&["GET_ENTITY_COORDS 1:2 false"]), at(Code::Arg, 2));
    add("here", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "SET_CAM_COORD $1 here true"]), at(Code::Arg, 3));
    add("&0", body(&["GET_ENTITY_COORDS &0 false"]), at(Code::Arg, 2));
    add("$k forward", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "SET_CAM_ACTIVE $2 true"]), at(Code::RefForward, 3));
    add("$k self", body(&["GET_CAM_COORD $1"]), at(Code::RefForward, 2));
    add(
        "$k out of range",
        b"# lbench vh-script/1 id=t pin=61ea9b7 results-from=5\nCREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false\nSET_CAM_ACTIVE $4 true\n".to_vec(),
        at(Code::RefRange, 3),
    );
    add("$k type i for v", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "SET_CAM_COORD $1 $1 true"]), at(Code::RefType, 3));
    add("$k type v for i", body(&["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 1 1 1", "DESTROY_CAM $1 false"]), at(Code::RefType, 3));
    add("$k type b for i", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "IS_CAM_INTERPOLATING $1", "DESTROY_CAM $2 false"]), at(Code::RefType, 4));
    add("$k in a float slot", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "GET_CAM_FOV $1", "SET_CAM_FOV $1 $2"]), at(Code::RefType, 4));
    add("$0", body(&["GET_CAM_COORD $0"]), at(Code::Arg, 2));
    add("absolute vector in SET_CAM_COORD", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "SET_CAM_COORD $1 100.5 200.25 10 true"]), at(Code::AbsVector, 3));
    add("absolute vector in POINT_CAM_AT_COORD", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "POINT_CAM_AT_COORD $1 1 2 3"]), at(Code::AbsVector, 3));
    add("offset component 201", body(&["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 201 0 0"]), at(Code::OffsetRange, 2));
    add("offset component -200.5", body(&["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 0 -200.5 0"]), at(Code::OffsetRange, 2));
    add("offset as $k", body(&["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 1 1 1", "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me $1"]), at(Code::Arg, 3));
    add("offset of veh", body(&["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS veh 1 1 1"]), at(Code::Arg, 2));
    add(
        "explosion at 10 m",
        body(&["SET_MAX_WANTED_LEVEL 0", "SET_ENTITY_INVINCIBLE me true", "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 10 0 0", "ADD_EXPLOSION $1 0 1.0 true false 0.5"]),
        at(Code::ExplosionUnsafe, 5),
    );
    add(
        "explosion at 19.9 m horizontal, 50 m up",
        body(&["SET_MAX_WANTED_LEVEL 0", "SET_ENTITY_INVINCIBLE me true", "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 19.9 0 50", "ADD_EXPLOSION $1 0 1.0 true false 0.5"]),
        at(Code::ExplosionUnsafe, 5),
    );
    add(
        "explosion before the safety lines",
        body(&["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 30 0 0", "ADD_EXPLOSION $1 0 1.0 true false 0.5", "SET_MAX_WANTED_LEVEL 0", "SET_ENTITY_INVINCIBLE me true"]),
        at(Code::ExplosionUnsafe, 3),
    );
    add(
        "explosion after invincibility was turned off",
        body(&["SET_MAX_WANTED_LEVEL 0", "SET_ENTITY_INVINCIBLE me true", "SET_ENTITY_INVINCIBLE me false", "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 30 0 0", "ADD_EXPLOSION $1 0 1.0 true false 0.5"]),
        at(Code::ExplosionUnsafe, 6),
    );
    add(
        "explosion at a camera coord",
        body(&["SET_MAX_WANTED_LEVEL 0", "SET_ENTITY_INVINCIBLE me true", "GET_FINAL_RENDERED_CAM_COORD", "ADD_EXPLOSION $1 0 1.0 true false 0.5"]),
        at(Code::ExplosionUnsafe, 5),
    );
    add("wait over 15 min in total", body(&["wait 600000", "wait 300000", "wait 1"]), at(Code::Budget, 4));
    add("wait over 600000", body(&["wait 600001"]), at(Code::Syntax, 2));
    add("wait with leading zero", body(&["wait 0100"]), at(Code::Syntax, 2));
    add("wait without value", body(&["wait"]), at(Code::Syntax, 2));
    add("WAIT upper case", body(&["WAIT 10"]), at(Code::CmdRefused, 2));
    add("1001-byte line", body(&[&"A".repeat(1001)]), at(Code::TooLarge, 2));
    add("non-ASCII byte", [H.as_bytes(), b"\nwait 0\xC3\xA9\n"].concat(), at(Code::Encoding, 2));
    add("UTF-8 BOM", [b"\xEF\xBB\xBF".as_slice(), H.as_bytes(), b"\n"].concat(), at(Code::Encoding, 1));
    add("tab", body(&["wait\t0"]), at(Code::Encoding, 2));
    add("lone CR", [H.as_bytes(), b"\nwait 0\rwait 0\n"].concat(), at(Code::Encoding, 2));
    add("NUL", [H.as_bytes(), b"\nwait 0\x00\n"].concat(), at(Code::Encoding, 2));
    add("blank line", body(&["wait 0", "", "wait 0"]), at(Code::BlankLine, 3));
    add("space-only line", body(&["   "]), at(Code::BlankLine, 2));
    add("double space", body(&["wait  0"]), at(Code::Syntax, 2));
    add("trailing space", body(&["GET_GAME_TIMER "]), at(Code::Syntax, 2));
    add("comma", body(&["SET_CLOCK_TIME 12,0,0 false"]), at(Code::Syntax, 2));
    add("parenthesis", body(&["GET_GAME_TIMER()"]), at(Code::Syntax, 2));
    add("free-text comment", body(&["# move the camera around"]), at(Code::Comment, 2));
    add("upper-case comment", body(&["# lbench Step 1"]), at(Code::Comment, 2));
    add("comment over 80", body(&[&format!("# lbench {}", "a".repeat(81))]), at(Code::Comment, 2));
    add("second header", body(&["# lbench vh-script/1 id=t pin=61ea9b7 results-from=1"]), at(Code::Comment, 2));
    add("indented comment", body(&[" # lbench x"]), at(Code::Syntax, 2));
    add("int over i32", body(&["SET_MAX_WANTED_LEVEL 2147483648"]), at(Code::Arg, 2));
    add("hex int", body(&["SET_MAX_WANTED_LEVEL 0x5"]), at(Code::Arg, 2));
    add("bool as 1", body(&["PAUSE_CLOCK 1 false"]), at(Code::Arg, 2));
    add("float over 10000", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "SET_CAM_FOV $1 10000.5"]), at(Code::Arg, 3));
    add("float exponent", body(&["CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false", "SET_CAM_FOV $1 1e2"]), at(Code::Arg, 3));
    add("hash with a space", body(&["CREATE_CAMERA \"DEFAULT SCRIPTED\" false"]), at(Code::Arg, 2));
    add("quoted int", body(&["SET_MAX_WANTED_LEVEL \"x\""]), at(Code::Arg, 2));
    add("no header", b"wait 0\n".to_vec(), at(Code::Header, 1));
    add("empty file", Vec::new(), at(Code::Header, 1));
    add("results-from=0", b"# lbench vh-script/1 id=t pin=61ea9b7 results-from=0\n".to_vec(), at(Code::Header, 1));
    add("results-from=100000", b"# lbench vh-script/1 id=t pin=61ea9b7 results-from=100000\n".to_vec(), at(Code::Header, 1));
    add("wrong pin", b"# lbench vh-script/1 id=t pin=5180b44 results-from=1\n".to_vec(), at(Code::Header, 1));
    add(".restore id without pred=", b"# lbench vh-script/1 id=t.restore pin=61ea9b7 results-from=1\n".to_vec(), at(Code::Header, 1));
    // R1-23 A caps.
    let mut l1025 = vec!["wait 0"; 1024];
    add("1,025 lines", body(&l1025), at(Code::TooLarge, 1025));
    l1025.pop();
    let _ = l1025;
    let gfc = vec!["GET_FRAME_COUNT"; 241];
    add("241 GET_FRAME_COUNT", body(&gfc), at(Code::Budget, 242));
    let mut big = String::new();
    for i in 0..65 {
        big.push_str(&format!("GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 30 {i} 0\nADD_EXPLOSION ${} 0 1.0 true false 0.5\n", i + 1));
    }
    let expl = [format!("{H}\nSET_MAX_WANTED_LEVEL 0\nSET_ENTITY_INVINCIBLE me true\n").as_bytes(), big.as_bytes()].concat();
    add("65 explosions", expl, at(Code::Budget, 3 + 2 * 64 + 2));
    v
}

/// The exact 65,536-byte file of R1-23 A (header + comment lines, ≤ 1,024
/// lines) and the same file plus one byte.
pub fn byte_cap_files() -> (Vec<u8>, Vec<u8>) {
    let mut s = format!("{H}\n");
    let full = format!("# lbench {}\n", "a".repeat(80));
    while script::MAX_BYTES - s.len() > full.len() {
        s.push_str(&full);
    }
    let rest = script::MAX_BYTES - s.len();
    assert!((10..=90).contains(&rest), "{rest}");
    s.push_str(&format!("# lbench {}\n", "b".repeat(rest - 10)));
    assert_eq!(s.len(), script::MAX_BYTES);
    let mut plus = s.clone();
    plus.insert(plus.len() - 1, 'b');
    (s.into_bytes(), plus.into_bytes())
}

/// A small hand-made predecessor with `results-from = rf`: `$rf` = camera
/// (`i`), `$rf+1` = offset (`v`).
pub fn hand_pred(id: &str, rf: u32) -> Vec<u8> {
    format!("# lbench vh-script/1 id={id} pin=61ea9b7 results-from={rf}\nCREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false\nGET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 0 0 1\n").into_bytes()
}

pub fn hand_restore(id: &str, pred_id: &str, rf: u32, pred: &[u8], body_lines: &[&str]) -> Vec<u8> {
    let mut s = format!("# lbench vh-script/1 id={id}.restore pin=61ea9b7 results-from={rf} pred={pred_id} pred-sha256={}", hex(&script::sha256(pred)));
    for l in body_lines {
        s.push('\n');
        s.push_str(l);
    }
    s.push('\n');
    s.into_bytes()
}

/// The R1-15 sentinels (synthetic, not world positions): the only
/// coordinate-like numbers allowed under `fixtures/vh/`.
pub const SENTINELS: [f64; 6] = [-1234.567, -1231.567, 4321.765, 4325.765, 2468.135, 2480.135];

/// R1-15: `Err` when any sentinel component, rounded (either way) to 0-3
/// decimals, appears in `out`. Signs are ignored (the unsigned form is a
/// substring of the signed one).
pub fn assert_no_sentinel(out: &str) -> Result<(), String> {
    for s in SENTINELS {
        let a = s.abs();
        for d in 0..=3i32 {
            let m = 10f64.powi(d);
            for v in [(a * m).floor() / m, (a * m).ceil() / m, (a * m).round() / m] {
                let t = format!("{v:.prec$}", prec = d as usize);
                if out.contains(&t) {
                    return Err(format!("sentinel form {t} in the output"));
                }
            }
        }
    }
    Ok(())
}

