// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench lab plan`: the dry run of the lab build (slice S4). It plans every
//! file operation a later `lab build` would do and performs none: this crate
//! has no write API (SR11) and never imports the output module.

pub mod cli;
pub mod disk;
pub mod plan;
pub mod render;
pub mod rules;
