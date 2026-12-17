// SPDX-License-Identifier: GPL-3.0-or-later
#![windows_subsystem = "windows"]
//! `mbench-launcher`: the Medusa Bench launcher window.

fn main() {
    // SECUI-10: before anything else, DLL search = System32 only.
    if !mbench_detect::sys::harden_dll_search() {
        return;
    }
    // R3: the one-time copy of the old data folder.
    mbench_detect::config::migrate_legacy_store_on_start();
    mbench_ui::ui::run();
}
