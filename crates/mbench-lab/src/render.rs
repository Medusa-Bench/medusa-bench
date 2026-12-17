// SPDX-License-Identifier: GPL-3.0-or-later
//! Human output of the plan: numbered ops, path classes only (`package:`, `R:`).

use crate::plan::Plan;
use mbench_core::sanitize_display;
use std::fmt::Write;

pub fn render_human(p: &Plan) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "mbench lab plan (dry run: nothing is written, nothing is created)");
    let _ = writeln!(o, "schema            {}", p.schema);
    let _ = writeln!(o, "rule version      {}", p.rule_version);
    let _ = writeln!(o, "identity key      {}", p.identity.identity_key);
    let i = &p.identity;
    let s = |x: &Option<String>| x.as_deref().map_or("-".to_string(), sanitize_display);
    let _ = writeln!(o, "larp.exe sha256   {}", s(&i.exe_sha256));
    let _ = writeln!(o, "OptiScaler        {}  ini sha256 {}  Dxgi {}", s(&i.optiscaler_version), s(&i.optiscaler_ini_sha256), s(&i.dxgi_spoof));
    let _ = writeln!(o, "UMD driver        {}", s(&i.umd_driver_version));
    for d in &i.d3d12 {
        let _ = writeln!(o, "{:<17} {} size {} mtime {}", d.name, d.path_class, d.size.map_or("-".into(), |x| x.to_string()), d.mtime.map_or("-".into(), |x| x.to_string()));
    }
    let _ = writeln!(o, "affects_blobs (lab env):");
    for (k, v) in &i.affects_blobs {
        let _ = writeln!(o, "  {k}={}", sanitize_display(v));
    }
    let _ = writeln!(o, "preflight:");
    let _ = writeln!(o, "  stable_across_launches {}", p.preflight.stable_across_launches);
    let _ = writeln!(o, "  parity_unknown {}", p.preflight.parity_unknown);
    for d in &p.preflight.player_vs_lab {
        let _ = writeln!(o, "  differs {}: {} -> {}", d.key, d.player.as_deref().map_or("-".to_string(), sanitize_display), sanitize_display(&d.lab));
    }
    let _ = writeln!(o, "DSTORAGE_POLICY={}", p.dstorage_policy);
    let _ = writeln!(o, "DSTORAGE_STATE baseline entries {}", p.dstorage_baseline.map_or("null".to_string(), |n| n.to_string()));
    let _ = writeln!(o, "ops:");
    for op in &p.ops {
        let _ = write!(o, "{:03} {}", op.n, op.op);
        if let Some(x) = &op.src {
            let _ = write!(o, " {x}");
        }
        if let Some(x) = &op.dst {
            let _ = write!(o, " -> {x}");
        }
        if let Some(r) = op.reason {
            let _ = write!(o, " ({r})");
        }
        if let Some(sz) = op.size {
            let _ = write!(o, " ({sz} bytes");
            if let Some(f) = op.files {
                let _ = write!(o, ", {f} files");
            }
            let _ = write!(o, ")");
        }
        if let Some(h) = &op.sha256 {
            let _ = write!(o, " sha256 {h}");
        }
        if let Some(c) = op.content {
            let _ = write!(o, " content {c:?}");
        }
        let _ = writeln!(o);
    }
    let _ = writeln!(o, "per launch (printed, not executed):");
    for l in &p.per_launch {
        let _ = writeln!(o, "  {l}");
    }
    let _ = writeln!(o, "disk: required {} bytes, free {} bytes, {}", p.disk.required_bytes, p.disk.free_bytes.map_or("unknown".to_string(), |x| x.to_string()), p.disk.verdict);
    for f in &p.flags {
        let _ = writeln!(o, "flag {} ({})", f.code, f.sev);
    }
    if let Some(pr) = &p.private {
        let _ = writeln!(o, "--- private (not share-safe) ---");
        let _ = writeln!(o, "package   {}", sanitize_display(&pr.package_dir));
        let _ = writeln!(o, "lab root  {}", sanitize_display(&pr.lab_root));
    }
    o
}
