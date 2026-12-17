// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench-stats/1` (slice S3): Tier-0 scene rendered fps from meter windows,
//! one launch-level model (t-based CI, realised MDE), reason codes and the
//! verdict ladder. Pure computation: no I/O, no paths.

pub mod finite;
pub mod model;
pub mod reason;
pub mod tdist;
pub mod tier0;
pub mod tost;

pub use finite::Finite;
pub use model::{compare, mde_pct, single_arm, ArmStat, Claim, Comparison, Obs};
pub use reason::{ladder, Code, Reason, Sev, Verdict};
pub use tier0::{event_codes, measure, windows_overlap, SceneMeasure, MAX_COVERAGE};

/// Every stat carries this provenance (`mbench-stats/1`, formula 6).
pub const BASIS: &str = "R-WIN";
pub const SOURCE: &str = "larp-meter";
