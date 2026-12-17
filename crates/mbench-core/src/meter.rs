// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared typed interface of the play.log meter (R3-2): plain data types only,
//! no parsing logic. The S2 parser produces them, S3 consumes them.
//!
//! All types are `deny_unknown_fields`, with no `flatten`, no `untagged` and
//! no bare `SafeStr`, so a deserialized document is as safe as a built one.
//! `WindowsDoc` is share-safe by construction: it has no `private` field
//! (SEC-F9) and holds only numbers, enums and validated strings.

use crate::safe::{SafeDate, SafeHex, SafeSchema, SafeTarget, SafeToken, SafeVersion};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Percentiles of the "times between presents" line, all in ms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intervals {
    pub shortest: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub longest: f64,
    pub step_p50: f64,
    pub step_p95: f64,
    pub step_max: f64,
}

/// The card-memory line, in MB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vram {
    pub local_used_mb: u32,
    pub local_budget_mb: u32,
    pub shared_used_mb: u32,
    pub shared_total_mb: u32,
}

/// One meter window (about 5 s of rendering).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeterWindow {
    pub seq: u32,
    /// Log timestamp of the fps line, ms since the log's first timestamp.
    /// Never a wall-clock time.
    pub t_end_ms: i64,
    pub n_frames: Option<u32>,
    pub fps: f64,
    pub ms_per_frame: f64,
    pub draws: Option<u32>,
    pub busy_pct: Option<u8>,
    pub dropped: Option<u32>,
    pub being_made: Option<u32>,
    pub indirect: Option<u32>,
    pub iv: Option<Intervals>,
    pub vram: Option<Vram>,
    pub segment: u32,
    pub in_world: bool,
    pub in_break: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManifestState {
    Loaded,
    Off,
    NotRead,
    NoEntries,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OptiFgKey {
    Enabled,
    FGInput,
    FGOutput,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum LogEventKind {
    BudgetDrop { from_mb: u32, to_mb: u32 },
    PipelineWait { ms: u32, frame: u64 },
    SceneBreak { index: u32, seconds: u32 },
    SessionMinute { minute: u32, fps: Option<f64>, gpu_wait_ms: Option<f64> },
    WarmManifest { state: ManifestState },
    PipelinesReady { made: u64, created_without_blob: u64, loaded_with_blob: u64, skipped_with_blob: u64, manifest_skipped: u64 },
    FrameInterval { requested_ms: f64, selected_ms: f64 },
    DstorageStore { entries: u64, mb: u64, cap_gb: u32, bad_records: u64 },
    DeviceRemoved,
    Panic,
    OptiLoaded { version: SafeVersion, commit: Option<SafeHex> },
    OptiFgConfig { key: OptiFgKey, value: SafeToken },
    OptiFrameCountJump,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogEvent {
    pub kind: LogEventKind,
    /// `seq` of the last window before the event (or of its own window for
    /// events derived from a window).
    pub after_seq: Option<u32>,
    pub t_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SegStart {
    FileStart,
    Gap,
    SceneBreak,
    NewSession,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub id: u32,
    pub first_seq: u32,
    pub last_seq: u32,
    pub start: SegStart,
    pub windows: u32,
    pub in_world: u32,
    /// Sum of `n_frames` over the segment's windows; `None` without frame counts.
    pub frames: Option<u64>,
    pub seconds: f64,
    pub tw_fps: Option<f64>,
    pub median_window_fps: Option<f64>,
    pub min_budget_mb: Option<u32>,
    pub capped_time_share: Option<f64>,
}

/// Counts of everything the parser did not understand (fail-closed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnparsedCounts {
    pub lines: u64,
    pub long_lines: u64,
    pub undecodable_lines: u64,
    pub no_envelope: u64,
    pub foreign_target: u64,
    pub meter: u64,
    pub meter_orphan: u64,
    pub opti_upscaler_lines: u64,
    pub truncated: bool,
    /// At most 64 keys; the rest goes to `by_target_overflow`.
    pub by_target: BTreeMap<SafeTarget, u64>,
    pub by_target_overflow: u64,
}

/// Maximum number of distinct `by_target` keys.
pub const BY_TARGET_MAX: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Variant {
    LarpCanonical,
    ForkVictory,
    Unknown,
}

/// Closed set of the S2 flag codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Flag {
    MeterUnparsed,
    NoFrameCount,
    VramBudgetDropped,
    VramNearBudget,
    ShaderCompile,
    DeviceRemoved,
    ColdManifest,
    Capped,
}

/// The S2 output (`mbench-windows/1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsDoc {
    pub schema: SafeSchema,
    pub variant: Variant,
    pub session_date: Option<SafeDate>,
    /// Draws per frame at or above which a window counts as "in the world" (Q1).
    pub in_world_draws: u32,
    pub windows: Vec<MeterWindow>,
    pub events: Vec<LogEvent>,
    pub segments: Vec<Segment>,
    pub unparsed: UnparsedCounts,
    pub flags: Vec<Flag>,
}

/// The in-world threshold (sessionwatch's "under 500 draws").
pub const IN_WORLD_DRAWS: u32 = 500;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_round_trips_and_rejects_unknown_fields() {
        let doc = WindowsDoc {
            schema: SafeSchema::new(crate::WINDOWS_SCHEMA).unwrap(),
            variant: Variant::LarpCanonical,
            session_date: SafeDate::new("2026-12-09"),
            in_world_draws: IN_WORLD_DRAWS,
            windows: vec![],
            events: vec![LogEvent { kind: LogEventKind::DeviceRemoved, after_seq: None, t_ms: 5 }],
            segments: vec![],
            unparsed: UnparsedCounts::default(),
            flags: vec![Flag::DeviceRemoved],
        };
        let j = serde_json::to_string(&doc).unwrap();
        assert!(j.contains("\"DEVICE_REMOVED\"") && j.contains("larp-canonical"));
        let back: WindowsDoc = serde_json::from_str(&j).unwrap();
        assert_eq!(back, doc);
        let extra = j.replacen("{\"schema\"", "{\"private\":1,\"schema\"", 1);
        assert!(serde_json::from_str::<WindowsDoc>(&extra).is_err());
    }
}
