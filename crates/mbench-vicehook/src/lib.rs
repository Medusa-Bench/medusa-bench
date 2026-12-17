// SPDX-License-Identifier: GPL-3.0-or-later
//! mbench-vicehook: the pinned ViceHook build (`pin`), `mbench vh verify`
//! (`verify`: is a file exactly that build, bytes only) and `mbench vh state`
//! (`state`: are a larp package and its three mods search folders clean,
//! pinned or foreign) from S6a; the native subset (`natives`), the console
//! script checker and generator (`script`) and `mbench analyze-vh` (`log`)
//! from S6b. Nothing here loads, maps or runs the DLL, starts a process, or
//! writes anything except the optional bin baseline and the generated
//! scripts, which go through `mbench_detect::out` (SR11).

pub mod director_log;
pub mod generic;
pub mod log;
pub mod manifest;
pub mod natives;
pub mod pin;
pub mod record;
pub mod script;
pub mod state;
pub mod verify;

pub use pin::Pin;
pub use state::{state, Report, VhEnv};
pub use verify::{verify, verify_with, Verified, VhRefuse};
