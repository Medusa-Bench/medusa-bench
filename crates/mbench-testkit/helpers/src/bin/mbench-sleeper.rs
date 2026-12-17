// SPDX-License-Identifier: GPL-3.0-or-later
//! S5-13 / SEC5-11 sleeping helper: a process that presents no frames and
//! sleeps for `argv[1]` seconds (default 600, capped at 3600), then exits 0.
//! Tests use its PID as a `pm capture --pid` target and kill it on drop.

fn main() {
    let secs = std::env::args().nth(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(600).min(3600);
    std::thread::sleep(std::time::Duration::from_secs(secs));
}
