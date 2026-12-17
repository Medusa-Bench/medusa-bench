// SPDX-License-Identifier: GPL-3.0-or-later
//! S5-9 / SEC5-3b / SEC5-6 spawn probe. Started by the code under test in
//! place of PresentMon; reports what it inherited as one JSON object on stdout:
//!
//! - `sentinel_inherited`: `GetHandleInformation(--sentinel <handle value>)`
//!   succeeded in this process (false = the handle was not inherited);
//! - `SetEvent` is also called on a valid sentinel value, so a parent that owns
//!   an event can tell true inheritance (its event becomes signalled) from a
//!   value that merely collides with an unrelated handle of this process;
//! - `image_load_flags` + `prefer_system32` / `no_remote` / `no_low_label`:
//!   `GetProcessMitigationPolicy(ProcessImageLoadPolicy)`;
//! - `cwd`, `env` (every variable, name and value), `env_names` (sorted);
//! - `in_job`: `IsProcessInJob(self, NULL)`;
//! - `child_spawn_ok` / `child_spawn_err`: whether this process could start a
//!   child of its own (a copy of itself with `--noop`); fails under
//!   `ActiveProcessLimit = 1`.
//!
//! `--marker <path>` writes a marker file first thing (the image-mismatch
//! test asserts it never appears: the process must die while suspended).
//! Unknown arguments are ignored. `--noop` exits 0 at once.

use mbench_testkit_helpers::{arg_value, has_flag};
use serde_json::json;
use windows::Win32::Foundation::{GetHandleInformation, HANDLE};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessMitigationPolicy, ProcessImageLoadPolicy, SetEvent};

fn main() {
    if has_flag("--noop") {
        return;
    }
    let marker_written = arg_value("--marker").map(|m| std::fs::write(m, b"probe ran").is_ok());

    let sentinel = arg_value("--sentinel").and_then(|s| s.to_str()?.parse::<u64>().ok());
    let (sentinel_inherited, sentinel_err) = match sentinel {
        Some(v) => {
            let mut flags = 0u32;
            // SAFETY: a query on a handle value; an invalid value fails cleanly.
            match unsafe { GetHandleInformation(HANDLE(v as usize as *mut _), &mut flags) } {
                Ok(()) => {
                    // SAFETY: only reached for a handle value valid in this process; fails cleanly for non-events.
                    let _ = unsafe { SetEvent(HANDLE(v as usize as *mut _)) };
                    (Some(true), None)
                }
                Err(e) => (Some(false), Some(e.code().0 as u32 & 0xFFFF)),
            }
        }
        None => (None, None),
    };

    let mut il: u32 = 0;
    // SAFETY: PROCESS_MITIGATION_IMAGE_LOAD_POLICY is a single DWORD of flags.
    let il_ok = unsafe { GetProcessMitigationPolicy(GetCurrentProcess(), ProcessImageLoadPolicy, (&mut il as *mut u32).cast(), 4) }.is_ok();

    let mut in_job = windows::core::BOOL(0);
    // SAFETY: pseudo handle of this process; out pointer is a local.
    let in_job_ok = unsafe { IsProcessInJob(GetCurrentProcess(), None, &mut in_job) }.is_ok();

    let (child_spawn_ok, child_spawn_err) = match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--noop").status()) {
        Ok(_) => (true, None),
        Err(e) => (false, e.raw_os_error()),
    };

    let mut env: Vec<(String, String)> = std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
    env.sort();
    let env_names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    let env_map: serde_json::Map<String, serde_json::Value> = env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).ok();

    let out = json!({
        "probe": "lbench-spawn-probe/1",
        "pid": std::process::id(),
        "marker_written": marker_written,
        "sentinel_inherited": sentinel_inherited,
        "sentinel_err": sentinel_err,
        "image_load_ok": il_ok,
        "image_load_flags": il,
        "no_remote": il & 1 != 0,
        "no_low_label": il & 2 != 0,
        "prefer_system32": il & 4 != 0,
        "in_job_ok": in_job_ok,
        "in_job": in_job.as_bool(),
        "child_spawn_ok": child_spawn_ok,
        "child_spawn_err": child_spawn_err,
        "cwd": cwd,
        "env_names": env_names,
        "env": env_map,
    });
    println!("{out}");
}
