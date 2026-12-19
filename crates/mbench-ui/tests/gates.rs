// SPDX-License-Identifier: GPL-3.0-or-later
//! Source and feature gates of the launcher (SECUI-3, -5, -9, -10, -1).
//! Patterns are built with `concat` so this file does not match itself.

use std::path::{Path, PathBuf};
use std::process::Command;

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn sources() -> Vec<(String, String)> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(crate_dir().join("src")).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "rs") {
            v.push((p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()));
        }
    }
    assert!(v.len() >= 10, "sources not found");
    v
}

fn code_lines(text: &str) -> Vec<(usize, &str)> {
    text.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")).map(|(i, l)| (i + 1, l)).collect()
}

fn pats(v: &[[&str; 2]]) -> Vec<String> {
    v.iter().map(|p| p.concat()).collect()
}

fn hits(file: &str, text: &str, ps: &[String]) -> Vec<String> {
    let mut bad = Vec::new();
    for (n, l) in code_lines(text) {
        for p in ps {
            if l.contains(p.as_str()) {
                bad.push(format!("{file}:{n}: {p}"));
            }
        }
    }
    bad
}

/// SECUI-5: focus, input, hooks, memory, injection, capture and network APIs
/// appear in no source line; SECUI-1: nothing that kills a process or job.
fn forbidden() -> Vec<String> {
    pats(&[
        ["SetForeground", "Window"],
        ["BringWindow", "ToTop"],
        ["SetActive", "Window"],
        ["SetFocus", ""],
        ["AttachThread", "Input"],
        ["Send", "Input"],
        ["keybd", "_event"],
        ["mouse", "_event"],
        ["Flash", "Window"],
        ["Message", "Box"],
        ["Read", "ProcessMemory"],
        ["Write", "ProcessMemory"],
        ["Create", "RemoteThread"],
        ["SetWindows", "HookEx"],
        ["Dwm", "RegisterThumbnail"],
        ["D3D", "11"],
        ["IDXGI", ""],
        ["WSA", "Startup"],
        ["Tcp", "Stream"],
        ["Udp", "Socket"],
        ["Tcp", "Listener"],
        ["Win", "Http"],
        ["URL", "Download"],
        ["Internet", "Open"],
        ["Terminate", "Process"],
        ["Terminate", "JobObject"],
        ["KILL_ON_JOB", "_CLOSE"],
        ["SetInformation", "JobObject"],
        [".ki", "ll("],
        ["Virtual", "AllocEx"],
        ["Load", "Library"],
        ["Shell", "Execute"],
        ["Post", "Message"],
        ["SetWindow", "Long"],
        ["dormant", "-knob"],
        ["dormant", "_knob"],
    ])
}

/// 0.1.3 named edit: web pages open through the shell's "open" verb (the
/// approval address given to explorer.exe opened the Documents folder). Only
/// in spawn.rs, only these two exact lines: the import and the call with the
/// literal "open" verb. Every other line naming that API still fails.
fn named_open_verb_line(file: &str, line: &str) -> bool {
    let import = ["use windows::Win32::UI::Shell::", "Shell", "ExecuteW;"].concat();
    let call = ["let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);"].concat();
    file == "spawn.rs" && (line.trim() == import || line.trim() == call)
}

/// 0.1.3 follow-up: each named open-verb line occurs exactly once in spawn.rs,
/// and the call sits inside `fn shell_open_web`, after its `web_url_ok` check.
/// A second copy of either line, or a call anywhere else, is a violation.
fn open_verb_placement(text: &str) -> Vec<String> {
    let import = ["use windows::Win32::UI::Shell::", "Shell", "ExecuteW;"].concat();
    let call = ["let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);"].concat();
    let lines: Vec<&str> = text.lines().collect();
    let mut bad = Vec::new();
    let imports = lines.iter().filter(|l| l.trim() == import).count();
    if imports != 1 {
        bad.push(format!("open-verb import occurs {imports} times (must be once)"));
    }
    let calls: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim() == call).map(|(i, _)| i).collect();
    if calls.len() != 1 {
        bad.push(format!("open-verb call occurs {} times (must be once)", calls.len()));
        return bad;
    }
    let c = calls[0];
    let Some(f) = lines.iter().position(|l| l.starts_with("fn shell_open_web(")) else {
        bad.push("no fn shell_open_web".to_string());
        return bad;
    };
    let end = lines[f..].iter().position(|l| *l == "}").map(|e| f + e);
    let inside = f < c && end.is_some_and(|e| c < e);
    if !inside || !lines[f..c].iter().any(|l| l.trim() == "if !web_url_ok(url) {") {
        bad.push(format!("open-verb call (line {}) is not inside fn shell_open_web after its web_url_ok check", c + 1));
    }
    bad
}

/// A minimal spawn.rs shape that passes [`open_verb_placement`], for its self-tests.
fn open_verb_sample() -> String {
    [
        "fn shell_open_web(url: &str) -> bool {\n",
        "    use windows::Win32::UI::Shell::", "Shell", "ExecuteW;\n",
        "    if !web_url_ok(url) {\n        return false;\n    }\n",
        "    unsafe {\n        let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);\n    }\n",
        "}\n",
    ]
    .concat()
}

fn open_verb_self_tests() {
    let ok = open_verb_sample();
    assert!(open_verb_placement(&ok).is_empty(), "{:?}", open_verb_placement(&ok));
    let call = ok.lines().find(|l| l.contains("let r = ")).unwrap().to_string();
    let import = ok.lines().find(|l| l.contains("use windows::Win32::UI::Shell::")).unwrap().to_string();
    // A second copy of the call, in another function or the same one, fails.
    assert!(!open_verb_placement(&format!("{ok}fn other() {{\n{call}\n}}\n")).is_empty());
    assert!(!open_verb_placement(&ok.replacen(&call, &format!("{call}\n{call}"), 1)).is_empty());
    // A second copy of the import fails.
    assert!(!open_verb_placement(&format!("{import}\n{ok}")).is_empty());
    // The call before the check, or with no check, fails.
    let check = "    if !web_url_ok(url) {\n        return false;\n    }\n";
    assert!(!open_verb_placement(&ok.replace(check, "")).is_empty());
    let moved = ok.replace(check, "").replace("    }\n}\n", &format!("    }}\n{check}}}\n"));
    assert!(!open_verb_placement(&moved).is_empty());
    // The call only outside fn shell_open_web fails.
    let outside = format!("{}fn other() {{\n{call}\n}}\n", ok.replace(&format!("{call}\n"), ""));
    assert!(!open_verb_placement(&outside).is_empty());
}

fn forbidden_hits(file: &str, text: &str, ps: &[String]) -> Vec<String> {
    let shell = ["Shell", "Execute"].concat();
    let mut bad = Vec::new();
    for (n, l) in code_lines(text) {
        for p in ps {
            if l.contains(p.as_str()) && !(*p == shell && named_open_verb_line(file, l)) {
                bad.push(format!("{file}:{n}: {p}"));
            }
        }
    }
    bad
}

#[test]
fn no_forbidden_api_in_any_source_line() {
    let ps = forbidden();
    let mut bad = Vec::new();
    for (f, t) in sources() {
        bad.extend(forbidden_hits(&f, &t, &ps));
    }
    assert!(bad.is_empty(), "forbidden APIs:\n{}", bad.join("\n"));
    // The matcher fires.
    assert!(!forbidden_hits("x.rs", &["unsafe { SetForeground", "Window(h) };"].concat(), &ps).is_empty());
    assert!(!forbidden_hits("x.rs", &["let _ = child.ki", "ll();"].concat(), &ps).is_empty());
    // 0.1.3: the named open-verb lines pass only in spawn.rs and only with "open".
    let call = ["        let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);"].concat();
    assert!(forbidden_hits("spawn.rs", &call, &ps).is_empty());
    assert!(!forbidden_hits("ui.rs", &call, &ps).is_empty());
    assert!(!forbidden_hits("spawn.rs", &call.replace("\"open\"", "\"edit\""), &ps).is_empty());
    assert!(!forbidden_hits("spawn.rs", &call.replace("ExecuteW(", "ExecuteExW("), &ps).is_empty());
    // Each named line exactly once, the call inside shell_open_web after its check.
    let spawn: Vec<String> = sources().into_iter().filter(|(f, _)| f == "spawn.rs").map(|(_, t)| t).collect();
    assert_eq!(spawn.len(), 1, "spawn.rs not found");
    let placed = open_verb_placement(&spawn[0]);
    assert!(placed.is_empty(), "{}", placed.join("\n"));
    open_verb_self_tests();
}

/// SECUI-5: the game window is never written to. Window-changing calls live in
/// the two files that own windows of their own, nowhere else.
#[test]
fn only_the_window_files_change_windows() {
    let ps = pats(&[["Send", "MessageW"], ["SetWindow", "Pos"], ["Show", "Window("], ["Move", "Window"], ["Destroy", "Window"], ["SetLayered", "WindowAttributes"], ["EnableWindow", ""]]);
    let mut bad = Vec::new();
    for (f, t) in sources() {
        if f == "ui.rs" || f == "overlaywin.rs" {
            continue;
        }
        bad.extend(hits(&f, &t, &ps));
    }
    assert!(bad.is_empty(), "window-changing calls outside ui.rs / overlaywin.rs:\n{}", bad.join("\n"));
    // The game-window finder only reads.
    let g = sources().into_iter().find(|(f, _)| f == "gamewin.rs").unwrap().1;
    for need in ["GetWindowRect", "IsWindow", "GetWindowThreadProcessId", "IsProcessInJob"] {
        assert!(g.contains(need), "{need}");
    }
}

/// SECUI-5: the overlay is click-through, never activated, never owned.
#[test]
fn overlay_never_activates() {
    let o = sources().into_iter().find(|(f, _)| f == "overlaywin.rs").unwrap().1;
    for need in ["WS_EX_NOACTIVATE", "WS_EX_TRANSPARENT", "WS_EX_LAYERED", "WS_EX_TOPMOST", "WS_EX_TOOLWINDOW", "MA_NOACTIVATE", "HTTRANSPARENT", "SW_SHOWNOACTIVATE", "SWP_NOACTIVATE", "WS_POPUP"] {
        assert!(o.contains(need), "{need}");
    }
    assert!(o.contains("None, None, Some(inst.into()), None)"), "overlay must have no parent/owner");
}

/// SECUI-3: process creation only in spawn.rs (the repo-wide gate allowlists
/// exactly that file; this one pins the other direction).
#[test]
fn process_creation_only_in_spawn_rs() {
    let ps = pats(&[["Command", "::new"], ["std::process::", "Command"], ["Create", "Process"], ["Shell", "Execute"], ["Win", "Exec"]]);
    let mut bad = Vec::new();
    let mut in_spawn = 0;
    for (f, t) in sources() {
        let h = hits(&f, &t, &ps);
        if f == "spawn.rs" {
            in_spawn = h.len();
        } else {
            bad.extend(h);
        }
    }
    assert!(bad.is_empty(), "process creation outside spawn.rs:\n{}", bad.join("\n"));
    assert!(in_spawn >= 1);
    let gates = std::fs::read_to_string(crate_dir().join("../mbench/tests/gates.rs")).unwrap();
    assert!(gates.contains(r#"ends_with(path, &["mbench-ui", "src", "spawn.rs"])"#), "spawn.rs missing from the s5_14b allowlist");
}

/// SECUI-3: the contract in spawn.rs is spelled out.
#[test]
fn spawn_contract_is_in_the_source() {
    let s = sources().into_iter().find(|(f, _)| f == "spawn.rs").unwrap().1;
    for need in ["CREATE_NO_WINDOW", "CREATE_NEW_PROCESS_GROUP", "Stdio::null()", "env_clear", "PRESENTMON_ENV"] {
        assert!(s.contains(need), "{need}");
    }
    assert!(!s.contains(".shell"), "no shell");
}

/// SECUI-1: nothing in the launcher kills a run (v0.1); L2 adds only a graceful stop request ("Stop after this scene").
#[test]
fn stop_is_not_offered() {
    let ui = sources().into_iter().find(|(f, _)| f == "ui.rs").unwrap().1;
    let lower = ui.to_lowercase();
    assert!(!lower.contains("id_stop") && !lower.contains("\"stop\""), "a Stop control exists");
}

/// SECUI-10: first statement of main hardens DLL search; the launcher refuses
/// to run elevated; the manifest-free binary asks for no elevation.
#[test]
fn main_hardens_dll_search_and_ui_refuses_elevated() {
    let m = sources().into_iter().find(|(f, _)| f == "main.rs").unwrap().1;
    let body = &m[m.find("fn main()").unwrap()..];
    let first = body.lines().skip(1).map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")).unwrap();
    assert!(first.contains("harden_dll_search()"), "{first}");
    let ui = sources().into_iter().find(|(f, _)| f == "ui.rs").unwrap().1;
    assert!(ui.contains("ProcessToken.elevated() != Some(false)"));
}

/// SECUI-5/-9: no windows feature for debugging, process memory or networking,
/// in the manifest and in the resolved feature tree.
#[test]
fn no_forbidden_windows_features() {
    let toml = std::fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    let ps: Vec<String> = ["Diagnostics_Debug", "System_Memory", "Networking", "NetworkManagement", "Win32_Security_Cryptography", "System_Diagnostics_Etw", "Graphics_Dwm", "Graphics_Direct3D", "Graphics_Dxgi", "UI_Input_Keyboard", "System_Pipes"].iter().map(|s| s.to_string()).collect();
    for p in ps.iter().filter(|p| !p.ends_with('_')) {
        assert!(!toml.contains(p.as_str()), "{p} in Cargo.toml");
    }
    // Dependencies: the path crates and `windows` only; nothing from the network.
    // Self-update named edit: `mbench-update` (signature check with System32
    // bcrypt.dll loaded at run time, staging, journaled switch; no network code).
    let deps: Vec<&str> = toml.lines().map(str::trim).filter(|l| l.contains(" = ") && !l.starts_with('#') && !l.starts_with("name") && !l.starts_with("version") && !l.starts_with("edition") && !l.starts_with("license") && !l.starts_with("publish") && !l.starts_with("path") && !l.starts_with("features")).collect();
    for d in deps {
        let name = d.split(" = ").next().unwrap();
        assert!(["mbench-detect", "mbench-runtime", "mbench-score", "mbench-sweep", "mbench-update", "mbench-vicehook", "mbench-testkit", "windows"].contains(&name), "unexpected dependency {name}");
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let o = Command::new(cargo).current_dir(crate_dir()).args(["tree", "-e", "features,normal", "--locked", "--offline", "-p", "mbench-ui", "--prefix", "none"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let tree = String::from_utf8_lossy(&o.stdout).into_owned();
    for bad in ["Networking", "NetworkManagement", "Diagnostics_Debug", "System_Memory", "hyper ", "reqwest ", "ureq ", "tokio ", "openssl "] {
        assert!(!tree.lines().any(|l| l.contains(bad) && (l.contains("feature") || l.starts_with(bad))), "{bad} in the resolved tree");
    }
}

/// Every source file is plain ASCII (nothing hidden in a string or comment).
#[test]
fn sources_are_ascii() {
    for (f, t) in sources() {
        assert!(t.is_ascii(), "{f} holds non-ASCII text");
    }
    let _: &Path = &crate_dir();
}
