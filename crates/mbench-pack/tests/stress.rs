// SPDX-License-Identifier: GPL-3.0-or-later
//! R20 S1 (SECST-12): the `stress` scene class and stress routes.

use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile, Compiled, ProbeMode};
use mbench_pack::{testpacks, vocab, Code, PackErr};

/// The builtin manifest with every plan native (not the lists, not the
/// disputed entries) promoted to `in_game`, for tests only: a stress scene
/// is not a probe scene, so with the real manifest it is PROOF_TOO_LOW
/// (asserted in `real_manifest_refuses_until_in_game`).
fn m() -> &'static Manifest {
    static M: std::sync::LazyLock<Manifest> = std::sync::LazyLock::new(|| {
        let t = manifest::MANIFEST_TOML;
        let (natives, rest) = t.split_at(t.find("[[buffer]]").unwrap());
        let promoted = natives.replace("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"synthetic test promotion (tests only)\"");
        Manifest::parse(&format!("{promoted}{rest}")).unwrap()
    });
    &M
}

#[test]
fn real_manifest_refuses_until_in_game() {
    let set = [testpacks::STRESS_A[0], testpacks::STRESS_A[1], testpacks::STRESS_A[2], testpacks::STRESS_A[3]];
    let e = compile(&testpacks::files(&set).unwrap(), manifest::builtin(), vocab::builtin(), &ProbeMode::Off).unwrap_err();
    assert_eq!(e.code, Code::ProofTooLow);
}

fn build(pack: &str, route: &str) -> Result<Compiled, PackErr> {
    let set = [("pack.toml", pack), testpacks::STRESS_A[1], testpacks::STRESS_A[2], ("paths/route-a.toml", route)];
    compile(&testpacks::files(&set).unwrap(), m(), vocab::builtin(), &ProbeMode::Off)
}

fn pack() -> &'static str {
    testpacks::STRESS_A[0].1
}

fn route() -> &'static str {
    testpacks::STRESS_A[3].1
}

fn code(pack: &str, route: &str) -> Code {
    build(pack, route).unwrap_err().code
}

#[test]
fn stress_pack_compiles_with_a_stable_route_hash() {
    let a = build(pack(), route()).unwrap();
    let drv = a.scenes.iter().find(|s| s.id == "drv-01").unwrap();
    assert_eq!(drv.class, "stress");
    assert_eq!(drv.position, 2);
    let h = drv.route_sha256.expect("stress scene carries its route hash");
    assert!(a.scenes.iter().filter(|s| s.id != "drv-01").all(|s| s.route_sha256.is_none()));
    // Stable: the same inputs give the same route hash and pack hash.
    let b = build(pack(), route()).unwrap();
    assert_eq!(b.scenes[2].route_sha256, Some(h));
    assert_eq!(a.pack_sha256, b.pack_sha256);
    // A comment or a file rename changes neither the route hash nor (comment) the pack hash.
    let c = build(pack(), &format!("# another comment\n{}", route())).unwrap();
    assert_eq!(c.scenes[2].route_sha256, Some(h));
    assert_eq!(c.pack_sha256, a.pack_sha256);
    // A moved point changes both.
    let moved = route().replacen("[-4394.5, 5555.75, 6.25]", "[-4394.5, 5556.75, 6.25]", 1);
    assert_ne!(moved, route());
    let d = build(pack(), &moved).unwrap();
    assert_ne!(d.scenes[2].route_sha256, Some(h));
    assert_ne!(d.pack_sha256, a.pack_sha256);
}

#[test]
fn packs_without_routes_keep_their_hash() {
    // The `routes` key joins the canonical JSON only when a route exists.
    // The corpus pins (tests/corpus) cover older pack hashes byte for byte;
    // here: no route, no route hash, and the hash is deterministic.
    let basic = compile(&testpacks::files(&testpacks::BASIC).unwrap(), m(), vocab::builtin(), &ProbeMode::Off).unwrap();
    let again = compile(&testpacks::files(&testpacks::BASIC).unwrap(), m(), vocab::builtin(), &ProbeMode::Off).unwrap();
    assert_eq!(basic.pack_sha256, again.pack_sha256);
    assert!(basic.scenes.iter().all(|s| s.route_sha256.is_none()));
}

#[test]
fn planted_numeric_triple_in_pack_toml_is_still_pack_coords() {
    let p = pack().replacen("route = \"paths/route-a.toml\"", "route = \"paths/route-a.toml\"\nstart = [-4444.5, 5555.75, 6.25]", 1);
    assert_eq!(code(&p, route()), Code::PackCoords);
    let p = pack().replacen("route = \"paths/route-a.toml\"", "route = \"paths/route-a.toml\"\npos = [1.0, 2.0, 3.0]", 1);
    assert_eq!(code(&p, route()), Code::PackCoords);
}

#[test]
fn route_and_class_rules() {
    // Stress needs a route; only stress may name one.
    assert_eq!(code(&pack().replacen("route = \"paths/route-a.toml\"\n", "", 1), route()), Code::ClassRule);
    let p = pack().replacen("class = \"controlled\"", "class = \"controlled\"\nroute = \"paths/route-a.toml\"", 1);
    assert_eq!(code(&p, route()), Code::ClassRule);
    // The route must be a route file under paths/.
    assert_eq!(code(&pack().replacen("paths/route-a.toml", "route-a.toml", 1), route()), Code::PackPath);
    assert_eq!(code(&pack().replacen("route = \"paths/route-a.toml\"", "route = \"paths/cam-a.toml\"", 1), route()), Code::PackMissing);
    // A camera can never use a route file as its path.
    let p = pack().replacen("camera = { type = \"static\", path = \"paths/cam-a.toml\" }", "camera = { type = \"static\", path = \"paths/route-a.toml\" }", 1);
    assert_eq!(code(&p, route()), Code::PackMissing);
    // A stress scene uses the gameplay camera.
    let (head, tail) = pack().split_at(pack().find("id = \"drv-01\"").unwrap());
    let p = format!("{head}{}", tail.replacen("camera = { type = \"gameplay\" }", "camera = { type = \"static\", path = \"paths/cam-a.toml\" }", 1));
    assert_eq!(code(&p, route()), Code::ClassRule);
    // Route rules surface as compile errors (speed over the SECST-5 cap, world domain).
    assert_eq!(code(pack(), &route().replacen("speed_mps = 14.0", "speed_mps = 25.0", 1)), Code::ArgDomain);
    assert_eq!(code(pack(), &route().replacen("[-4394.5, 5635.75, 6.25]", "[-24394.5, 5635.75, 6.25]", 1)), Code::ArgDomain);
    assert_eq!(code(pack(), &route().replacen("repeat = 2", "repeat = 9", 1)), Code::PathBounds);
    assert_eq!(code(pack(), &route().replacen("bucket = \"all\"", "bucket = \"early\"", 1)), Code::Schema);
    assert_eq!(code(pack(), &route().replacen("repeat = 2", "repeat = 2\nextra = 1", 1)), Code::UnknownKey);
}

#[test]
fn stress_scenes_run_last() {
    // A non-stress scene after a stress scene (before the closing anchor) is ORDER.
    let p = pack().replacen("order = [\"base-01\", \"ctl-01\", \"drv-01\", \"base-01\"]", "order = [\"base-01\", \"drv-01\", \"ctl-01\", \"base-01\"]", 1);
    assert_eq!(code(&p, route()), Code::Order);
    // The anchor scene is never a stress scene.
    let p = pack().replacen("class = \"gate\"", "class = \"stress\"\nroute = \"paths/route-a.toml\"", 1);
    assert!(matches!(code(&p, route()), Code::ClassRule));
}
