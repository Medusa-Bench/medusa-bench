// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-1 fake launch tool (test artifact only). Stands in for
//! `tools\run-test.ps1` when `mbench-sweep` runs on a fake package tree.
//!
//! Fixed args (from the test's tool command): `--root <fake root> --runs
//! <fake runs> --mode <ok|hang|outside|fail|mutate|nomarker|pmlive>`, optionally
//! `--grandchild <exe>`, `--fail-on <idx>`, `--hold-ms <n>` (pmlive); then the runner's own args
//! (`-Name <n> -SweepId <id> ...`). Mode `ok` writes the output folder
//! `<runs>\<utc date>\<Name>\` like the tool: `args.txt` (argv),
//! `summary.json` (the planned env, world reached), `logs\play.log`
//! (OptiScaler and settings canaries read from the fake root) and
//! `logs\play.log.err` (meter windows; fps from the OptiScaler value).
//!
//! V1-1F.1 mode `pmlive`: the same output folder as `ok`; then it truncates
//! the live `<root>\logs\play.log(.err)` (as the real tool's redirection
//! does before the game exists), starts one `<root>\bin\larp.exe 60` (the
//! testkit `FakeLarp` image; absent → exit 1), only then writes the same
//! log text and meter lines into the live files, holds `--hold-ms`
//! (default 3000), kills and reaps that process and exits 0.
//!
//! V1-2a (PLAN-V1 scope 7): with none of the inputs below the output is
//! byte-identical to before. With `-OverheadHooked` in its argv (the hooked
//! dormant arm) it omits `LARP_NO_MODS=1`, writes `<out>\vh\ViceHook.log`
//! (version, a known build, natives, a loaded plugin, `ready`; no fault and
//! no stays-off line) and `<out>\vh\lbench-director.log` (`LBDIRECTOR 1`,
//! `START`, `DORMANT NO_PLAN`, `END`), the expected larp `mod loaded` lines
//! (both forms) and the `.asi` left to its host, and adds to `summary.json`
//! a `vicehook` object (`vh_state_after: "CLEAN"`, `vh_uninstall_failed:
//! false`) and a `director` object (`plan_sha256: null`,
//! `console_run_seen: false`). `-FrameCap <n>` → `LARP_FRAME_RATE=<n>`.
//! Fixed args: `--fps <f>` (base fps), `--hooked-fps-pct <p>` (hooked fps
//! × (1 + p/100)), `--busy <n>` / `--busy-unknown` (the meter line's busy
//! part), `--cold-on <idx>` (a `pipeline warm manifest: not read` line on
//! attempt 0 of launch `<idx>`), `--no-hook-logs`, `--plain-mod-line` (a
//! larp `mod loaded` line in a plain launch), `--jitter-pct <p>` (launch
//! fps × (1 + p/100 · sin(1.7 · idx)), so launches differ and a Welch
//! interval is defined; without it every launch's meter fps is the same).
//!
//! V1-2b (PLAN-V1 V1-2b scope 7): every output above is unchanged. With
//! `-OverheadHostIdle` in its argv (R13 arm B, ViceHook alone) it omits
//! `LARP_NO_MODS=1`, adds to `summary.json` a `vicehook` object
//! (`vh_state_after: "CLEAN"`, `vh_uninstall_failed: false`, `scripts`,
//! `segments` and `codes` empty) and no `director` key, writes the
//! `ViceHook` `mod loaded` lines (both forms) and no `.asi` line, and,
//! unless `--no-hook-logs`, `<out>\vh\ViceHook.log` (version, a known build,
//! natives, the no-`.asi` line, `ready`) and a banner-only
//! `<out>\vh\ViceConsole.log`, and no Director log. `--hooked-fps-pct`
//! applies to host-idle launches too.

use mbench_testkit_helpers::{arg_value, has_flag};
use std::path::{Path, PathBuf};

fn val(flag: &str) -> Option<String> {
    arg_value(flag).map(|v| v.to_string_lossy().into_owned())
}

fn ini_value(p: &Path, key: &str) -> String {
    let t = std::fs::read_to_string(p).unwrap_or_default();
    for l in t.lines() {
        if let Some((k, v)) = l.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                return v.split(';').next().unwrap_or("").trim().to_string();
            }
        }
    }
    String::new()
}

fn utc_date() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let z = ms / 86_400_000 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

fn main() {
    let root = PathBuf::from(val("--root").expect("--root"));
    let runs = PathBuf::from(val("--runs").expect("--runs"));
    let mode = val("--mode").unwrap_or_else(|| "ok".into());
    let name = val("-Name").expect("-Name");
    let idx: usize = name.split('-').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let attempt: u32 = name.split('-').nth(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let hooked = has_flag("-OverheadHooked");
    // V1-2b: the ViceHook host-idle arm (R13 arm B).
    let host_idle = has_flag("-OverheadHostIdle");
    if val("--fail-on").and_then(|s| s.parse::<usize>().ok()) == Some(idx) || mode == "fail" {
        std::process::exit(1);
    }
    let out = runs.join(utc_date()).join(&name);
    std::fs::create_dir_all(out.join("logs")).unwrap();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    std::fs::write(out.join("args.txt"), argv.join("\n")).unwrap();
    let opti = root.join("bin").join("OptiScaler.ini");
    let settings = root.join("data").join("7952987A").join("settings.ini");
    if mode == "mutate" {
        // A runtime-like rewrite of a non-allowlisted byte during the launch.
        let t = std::fs::read_to_string(&opti).unwrap().replace("CheckForUpdate = false", "CheckForUpdate = auto");
        std::fs::write(&opti, t).unwrap();
    }
    let r = root.to_string_lossy();
    let mut env = vec![
        format!("LARP_CACHE_DIR={r}\\cache"),
        format!("LARP_DATA_DIR={r}\\data"),
        format!("LARP_FRAME_RATE={}", val("-FrameCap").unwrap_or_else(|| "60".into())),
        format!("LARP_DLSS_PATH={r}\\bin\\dlss"),
        format!("LARP_FSR_PATH={r}\\bin\\fsr"),
        "LARP_DS_TRIGGERS=1".into(),
        "LARP_PROMPTS=keys".into(),
        "LARP_TRAINER=1".into(),
        format!("LARP_INPUT_SCRIPT={}", runs.join("input").join("menu.txt").display()),
    ];
    if let Some(extra) = val("-ExtraEnv") {
        env.extend(extra.split(',').map(String::from));
    }
    if !hooked && !host_idle {
        env.push("LARP_NO_MODS=1".into());
    }
    let mut summary = serde_json::json!({ "name": name, "stop_reason": "soak done", "exit_code": 0, "world_reached_s": 42, "env": env });
    if hooked {
        summary["vicehook"] = serde_json::json!({ "vh_state_after": "CLEAN", "vh_uninstall_failed": false });
        summary["director"] = serde_json::json!({ "plan_sha256": null, "console_run_seen": false });
    } else if host_idle {
        summary["vicehook"] = serde_json::json!({ "vh_state_after": "CLEAN", "vh_uninstall_failed": false, "scripts": [], "segments": [], "codes": [] });
    }
    std::fs::write(out.join("summary.json"), serde_json::to_vec_pretty(&summary).unwrap()).unwrap();
    let up = ini_value(&opti, "Dx12Upscaler");
    let (s_up, s_mode) = (ini_value(&settings, "upscaler"), ini_value(&settings, "upscaler_mode"));
    let mut play = format!(
        "2026-12-09T10:00:00.000000Z  INFO larp: start\n[info] Config parameters:\n[info] Upscalers.Dx12Upscaler: {up}\n2026-12-09T10:00:01.000000Z  INFO larp_hle::settings: settings       C:\\x\\settings.ini: 2 of 114 options set: upscaler={s_up}, upscaler_mode={s_mode}\n"
    );
    let mods = root.join("mods");
    if hooked {
        let (dll, asi) = (mods.join("ViceHook.dll"), mods.join("lbench-director.asi"));
        play.push_str(&format!("2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=ViceHook path={}\nMod ViceHook loaded ({}).\n", dll.display(), dll.display()));
        play.push_str(&format!("2026-12-09T10:00:00.600000Z  INFO larp::mods: mod left to its plugin host mod_name=lbench-director path={} host={}\nMod lbench-director: left to ViceHook.dll, which loads the .asi files beside it.\n", asi.display(), dll.display()));
        if !has_flag("--no-hook-logs") {
            std::fs::create_dir_all(out.join("vh")).unwrap();
            let hook = format!(
                "[10:00:00.100] ViceHook 0.6.0 in {m}\n[10:00:00.200] game image at 00007FF850530000 (larp-image-0.dll), build 1794606036 (Xbox Series 1.0.2.1)\n[10:00:00.300] natives bound: 6820\n[10:00:00.400] plugin lbench-director.asi loaded\n[10:00:00.500] ready: ` opens the console, Insert reloads the plugins\n",
                m = mods.display()
            );
            std::fs::write(out.join("vh").join("ViceHook.log"), hook).unwrap();
            std::fs::write(out.join("vh").join("lbench-director.log"), "LBDIRECTOR 1\n5 START hook=000600 build=1794606036\n6 DORMANT NO_PLAN\n90000 END\n").unwrap();
        }
    } else if host_idle {
        let dll = mods.join("ViceHook.dll");
        play.push_str(&format!("2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=ViceHook path={}\nMod ViceHook loaded ({}).\n", dll.display(), dll.display()));
        if !has_flag("--no-hook-logs") {
            std::fs::create_dir_all(out.join("vh")).unwrap();
            let hook = format!(
                "[10:00:00.100] ViceHook 0.6.0 in {m}\n[10:00:00.200] game image at 00007FF850530000 (larp-image-0.dll), build 1794606036 (Xbox Series 1.0.2.1)\n[10:00:00.300] natives bound: 6820\n[10:00:00.400] no .asi plugins in {m} (ViceMenu.asi and other plugins go beside ViceHook.dll)\n[10:00:00.500] ready: ` opens the console, Insert reloads the plugins\n",
                m = mods.display()
            );
            std::fs::write(out.join("vh").join("ViceHook.log"), hook).unwrap();
            std::fs::write(out.join("vh").join("ViceConsole.log"), "[2026-12-09 10:00:00] ViceHook console: type help. ` toggles the console\n").unwrap();
        }
    } else if has_flag("--plain-mod-line") {
        let dll = mods.join("x.dll");
        play.push_str(&format!("2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=x path={}\nMod x loaded ({}).\n", dll.display(), dll.display()));
    }
    std::fs::write(out.join("logs").join("play.log"), play).unwrap();
    let mut fps: f64 = match (val("--fps").and_then(|s| s.parse::<f64>().ok()), up.as_str()) {
        (Some(f), _) => f,
        (None, "xess") => 41.2,
        (None, _) => 40.0,
    };
    if hooked || host_idle {
        if let Some(p) = val("--hooked-fps-pct").and_then(|s| s.parse::<f64>().ok()) {
            fps *= 1.0 + p / 100.0;
        }
    }
    if let Some(p) = val("--jitter-pct").and_then(|s| s.parse::<f64>().ok()) {
        fps *= 1.0 + p / 100.0 * (1.7 * idx as f64).sin();
    }
    let busy = match val("--busy") {
        Some(n) => format!("the card about {n}% busy"),
        None if has_flag("--busy-unknown") => "the card's busy share unknown (no card clock)".to_string(),
        None => "the card about 50% busy".to_string(),
    };
    let mut err = String::from("2026-12-09T10:00:00.000000Z  INFO larp_gpu::frame: frame interval: requested and selected interval=16.667ms selected=16.667ms\n");
    if attempt == 0 && val("--cold-on").and_then(|s| s.parse::<usize>().ok()) == Some(idx) {
        err.push_str("2026-12-09T10:00:00.500000Z  INFO larp_gpu::pipeline::manifest: pipeline warm manifest: not read (no file)\n");
    }
    for k in 1..=6 {
        let f = fps * (1.0 + 0.002 * ((idx as f64 + k as f64).sin()));
        err.push_str(&format!(
            "2026-12-09T10:00:{:02}.000100Z  INFO larp_gpu::host: {f:.1} fps, {:.1} ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), 1200 draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; {busy}\n",
            5 * k,
            1000.0 / f
        ));
    }
    std::fs::write(out.join("logs").join("play.log.err"), err).unwrap();
    match mode.as_str() {
        "hang" => {
            if let Some(g) = val("--grandchild") {
                let _ = std::process::Command::new(g).arg("600").spawn();
            }
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
        "outside" => {
            std::fs::write(out.join("outside.req"), b"1").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
        "pmlive" => pmlive(&root, &out),
        _ => {}
    }
}

/// Mode `pmlive` (V1-1F.1 PV round 5), after the `ok` output folder exists.
fn pmlive(root: &Path, out: &Path) {
    let hold: u64 = val("--hold-ms").and_then(|s| s.parse().ok()).unwrap_or(3000);
    let live = root.join("logs");
    std::fs::create_dir_all(&live).unwrap();
    std::fs::write(live.join("play.log"), b"").unwrap();
    std::fs::write(live.join("play.log.err"), b"").unwrap();
    let exe = root.join("bin").join("larp.exe");
    if !exe.is_file() {
        std::process::exit(1);
    }
    let Ok(mut game) = std::process::Command::new(&exe).arg("60").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else {
        std::process::exit(1);
    };
    for n in ["play.log", "play.log.err"] {
        std::fs::write(live.join(n), std::fs::read(out.join("logs").join(n)).unwrap()).unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(hold));
    let _ = game.kill();
    let _ = game.wait();
}
