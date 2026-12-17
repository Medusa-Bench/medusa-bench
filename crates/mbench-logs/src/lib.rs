// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench analyze-log`: the play.log meter parser (slice S2). Read-only: this
//! crate contains no write API (SR11).

pub mod adapter;
pub mod analyze;
pub mod cli;
pub mod grammar;
pub mod parse;
pub mod runlog;
pub mod render;

pub use parse::{parse_reader, parse_reader_for_profile, parse_reader_with, Parsed, PrivateLogFacts};
