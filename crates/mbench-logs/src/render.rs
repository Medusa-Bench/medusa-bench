// SPDX-License-Identifier: GPL-3.0-or-later
//! Human summary of a `WindowsDoc`. Share-safe: numbers, enums and relative
//! offsets only; no paths, no times of day.

use crate::analyze::summarize;
use crate::parse::PrivateLogFacts;
use mbench_core::{sanitize_display, LogEventKind, WindowsDoc};
use std::fmt::Write;

fn opt(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".to_string(), |x| format!("{x:.2}"))
}

pub fn render_human(doc: &WindowsDoc) -> String {
    let s = summarize(doc);
    let mut o = String::new();
    let _ = writeln!(o, "mbench analyze-log ({})", doc.schema);
    let variant = serde_json::to_string(&doc.variant).unwrap_or_default();
    let _ = writeln!(o, "variant        {}   session date {}", variant.trim_matches('"'), doc.session_date.as_ref().map_or("unknown".to_string(), |d| d.to_string()));
    let _ = writeln!(o, "windows        {} ({} in the world, draws >= {}), {} segments, span {:.0} s", s.all.windows, s.in_world.windows, doc.in_world_draws, doc.segments.len(), s.span_seconds);
    let _ = writeln!(o, "rendered fps   time-weighted: all {} | in the world {}", opt(s.all.tw_fps), opt(s.in_world.tw_fps));
    let _ = writeln!(o, "               median window: all {} | in the world {}", opt(s.all.median_fps), opt(s.in_world.median_fps));
    let _ = writeln!(o, "frames         {} over {:.1} s of windows", s.all.frames.map_or("n/a".to_string(), |f| f.to_string()), s.all.seconds);
    if let (Some(a), Some(b)) = (s.first_budget_mb, s.min_budget_mb) {
        let _ = writeln!(o, "card budget    first {a} MB, minimum {b} MB, {} drop event(s)", s.budget_drops);
    }
    let _ = writeln!(o, "waits          windows with pipelines being made: {}; longest pipeline wait: {}", s.windows_being_made, s.longest_wait_ms.map_or("none".to_string(), |m| format!("{m} ms")));
    let count = |f: fn(&LogEventKind) -> bool| doc.events.iter().filter(|e| f(&e.kind)).count();
    let _ = writeln!(
        o,
        "events         scene breaks {}, session minutes {}, device removed {}, panics {}, frame-count jumps {}",
        count(|k| matches!(k, LogEventKind::SceneBreak { .. })),
        count(|k| matches!(k, LogEventKind::SessionMinute { .. })),
        count(|k| matches!(k, LogEventKind::DeviceRemoved)),
        count(|k| matches!(k, LogEventKind::Panic)),
        count(|k| matches!(k, LogEventKind::OptiFrameCountJump)),
    );
    for e in &doc.events {
        match &e.kind {
            LogEventKind::WarmManifest { state } => {
                let _ = writeln!(o, "warm manifest  {state:?}");
            }
            LogEventKind::OptiLoaded { version, commit } => {
                let _ = writeln!(o, "OptiScaler     v{version}{}", commit.as_ref().map_or(String::new(), |c| format!(" ({c})")));
            }
            LogEventKind::OptiFgConfig { key, value } => {
                let _ = writeln!(o, "OptiScaler     FrameGen.{key:?} = {value}");
            }
            _ => {}
        }
    }
    if let Some(ms) = doc.events.iter().rev().find_map(|e| if let LogEventKind::FrameInterval { selected_ms, .. } = e.kind { Some(selected_ms) } else { None }) {
        let _ = writeln!(o, "frame interval selected {ms:.3} ms");
    }
    let flags: Vec<String> = doc.flags.iter().map(|f| serde_json::to_string(f).unwrap_or_default().trim_matches('"').to_string()).collect();
    let _ = writeln!(o, "flags          {}", if flags.is_empty() { "none".to_string() } else { flags.join(" ") });
    let u = &doc.unparsed;
    let _ = writeln!(
        o,
        "unparsed       lines {}, long {}, undecodable {}, no envelope {}, foreign target {}, meter {}, meter orphan {}{}",
        u.lines,
        u.long_lines,
        u.undecodable_lines,
        u.no_envelope,
        u.foreign_target,
        u.meter,
        u.meter_orphan,
        if u.truncated { ", TRUNCATED at the size cap" } else { "" }
    );
    let by: u64 = u.by_target.values().sum::<u64>() + u.by_target_overflow;
    let _ = writeln!(o, "               {} line(s) of recognised targets matched no grammar ({} target(s))", by, u.by_target.len());
    let _ = writeln!(o, "segments");
    for g in &doc.segments {
        let _ = writeln!(
            o,
            "  #{:<2} {:?}: {} windows ({} in the world), {:.0} s, time-weighted {} fps, median {}, min budget {}{}",
            g.id,
            g.start,
            g.windows,
            g.in_world,
            g.seconds,
            opt(g.tw_fps),
            opt(g.median_window_fps),
            g.min_budget_mb.map_or("n/a".to_string(), |m| format!("{m} MB")),
            g.capped_time_share.map_or(String::new(), |c| format!(", {:.0}% at the cap", c * 100.0)),
        );
    }
    o
}

/// The extra block printed only with `--include-private`.
pub fn render_private(p: &PrivateLogFacts) -> String {
    let mut o = String::from("--- private (not share-safe) ---\n");
    let _ = writeln!(o, "first timestamp {}", p.first_timestamp.as_deref().map_or("n/a".to_string(), sanitize_display));
    let _ = writeln!(o, "last timestamp  {}", p.last_timestamp.as_deref().map_or("n/a".to_string(), sanitize_display));
    let _ = writeln!(o, "dstorage dir    {}", p.dstorage_dir.as_deref().map_or("n/a".to_string(), sanitize_display));
    o
}
