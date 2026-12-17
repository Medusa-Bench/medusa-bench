// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench report` (slice S3): run input → `run.json` (`mbench-run/1`),
//! a self-contained offline `report.html` and a `share.txt` share code, all
//! written through `mbench_detect::out` after the privacy self-test.
//! Imports (`--import`) are rendered as data only.

pub mod b64;
pub mod cli;
pub mod evaluate;
pub mod evidence;
pub mod html;
pub mod key;
pub mod run;
pub mod runinput;
pub mod setup_in;
pub mod share;
pub mod view;
