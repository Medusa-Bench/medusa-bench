// SPDX-License-Identifier: GPL-3.0-or-later
//! mbench-presentmon (S5). S5a: pin, locate and verify the official
//! PresentMon 2.6.1 console exe (`mbench pm verify-exe`). S5b: permission
//! check (`perm`), argument vector and pm output location (`cmd`), ETW sessions
//! (`etw`, the only ETW caller), process creation (`spawn`, the only process
//! creator), `pm self-test` (`selftest`) and `pm capture`
//! (`capture`). S5c: the CSV layer
//! (`csv`: layout, streamed reader, field validators) and the ingest
//! (`ingest`: row selection, typed summary and series, `pm ingest`), the S3
//! predicate (`fg`: may a capture clear `FG_UNMEASURED`), and `pm capture`
//! wired to the ingest. Files are created only through `mbench_detect::out`
//! (SR11).

pub mod acl;
pub mod capture;
pub mod cmd;
pub mod csv;
pub mod etw;
pub mod fg;
pub mod ingest;
pub mod live;
pub mod locate;
pub mod pdh;
pub mod perm;
pub mod pin;
pub mod selftest;
pub mod spawn;
pub mod stream;
pub mod trust;

pub use fg::{fg_evidence, FgEvidence, PmFgCode, PmFgConf};
pub use ingest::{ingest_file, ingest_reader, IngestErr, QpcFreq, Req as IngestReq};
pub use locate::{locate, verify, verify_with, PmEnv, PmRefuse, VerifiedExe};
pub use perm::PermState;
pub use pin::Pin;
