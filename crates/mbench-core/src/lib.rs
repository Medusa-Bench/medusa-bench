// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared types for mbench: share-safe typed fields, the untrusted-string
//! sanitizer and the privacy self-test (PLAN constraint 4, SR2, SR3).

pub mod meter;
pub mod pm;
pub mod pmwin;
pub mod privacy;
pub mod run2;
pub mod schema;
pub mod safe;

pub use privacy::{Needle, NeedleKind, Needles, PrivacyHit};
pub use meter::*;
pub use pm::{FrameKind, PmCapture, PmCode, PmFrame, PmPrivate, PmProvenance, PmSeries, PmSummary, PmTimeUnit, PmValidity, PMCAPTURE_SCHEMA, PM_VERSION};
pub use safe::{sanitize_display, Kind, SafeBranch, SafeDate, SafeDriver, SafeHex, SafeImportModel, SafeKey, SafeModel, SafeProfileId, SafeSchema, SafeStr, SafeTarget, SafeToken, SafeVersion, Sha256Hex};

/// Schema id of `mbench detect --json`.
pub const DETECT_SCHEMA: &str = "mbench-detect/1";
/// Schema ids of the other mbench documents (R3-2).
pub const WINDOWS_SCHEMA: &str = "mbench-windows/1";
pub const RUN_SCHEMA: &str = "mbench-run/1";
/// V1-7: the v2 run document (written for every new run) and its evidence file.
pub const RUN2_SCHEMA: &str = "mbench-run/2";
pub const EVIDENCE_SCHEMA: &str = "mbench-evidence/1";
/// Frozen: the stat definition id carried in run documents (`def`), not a document schema.
pub const STATS_SCHEMA: &str = "lbench-stats/1";
pub const LABPLAN_SCHEMA: &str = "mbench-labplan/1";
