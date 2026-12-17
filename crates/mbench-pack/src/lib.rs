// SPDX-License-Identifier: GPL-3.0-or-later
//! mbench-pack (PLAN-V1 V1-3): the scene-pack format `lbench-scenepack/1`,
//! its compiler, the `lbench-plan/2` encoder and reference decoder, the
//! mutation corpus, the host side of the one-launch binding (arm event,
//! nonce) and the offline-config check.
//!
//! Trust boundary: a pack folder is untrusted input. It is read through
//! `mbench_detect::fsread` by handle (no reparse following, one hard link,
//! final path inside the pack root), size-capped before parsing, parsed with
//! the `toml` crate's recursion limit, depth-checked on the parsed tree and
//! deserialised with `deny_unknown_fields`. No pack integer or string ever
//! becomes a native id, model hash or handle: those come only from the
//! compiled-in manifest table.

pub mod arm;
pub mod canon;
pub mod card;
pub mod cheader;
pub mod corpus;
mod error;
pub mod fsio;
pub mod manifest;
pub mod nonce;
pub mod offline;
pub mod pack;
pub mod path;
pub mod profile;
pub mod quick;
pub mod session;
pub mod plan;
pub mod route;
pub mod testpacks;
mod tree;
pub mod vocab;

pub use error::{Code, PackErr};
