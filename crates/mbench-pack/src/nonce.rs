// SPDX-License-Identifier: GPL-3.0-or-later
//! The one-launch nonce (SECV13-11): 16 bytes from the system CSPRNG
//! through `getrandom` 0.4.4 (the version already in the lock), which calls
//! `ProcessPrng` in bcryptprimitives.dll, the primary interface to the
//! Windows system RNG (as Rust std does). The plan's alternative,
//! `BCryptGenRandom`, would add a non-KnownDLL static import (bcrypt.dll) to
//! mbench.exe, which the A#11 import allowlist refuses. Never derived
//! from a clock, a process id, a counter or the corpus PRNG (source gate).
//! An all-zero draw is refused and nothing is written.
//!
//! "Never exported": the raw nonce may appear only in the temporary plan,
//! the launched process environment, the arm event name and the tool
//! command line of one launch. No `pack` verb prints it.

use crate::error::{err, Code, PackErr};

/// Draw a fresh nonce.
pub fn new_nonce() -> Result<[u8; 16], PackErr> {
    let mut buf = [0u8; 16];
    if getrandom::fill(&mut buf).is_err() {
        return err(Code::NonceSource, "the system random source failed");
    }
    check_nonce(buf)
}

/// Refuse an all-zero nonce.
pub fn check_nonce(n: [u8; 16]) -> Result<[u8; 16], PackErr> {
    if n == [0; 16] {
        return err(Code::NonceZero, "the random source returned all zero");
    }
    Ok(n)
}

/// Lower-case hex of a nonce (event name, env token).
pub fn nonce_hex(n: &[u8; 16]) -> String {
    crate::manifest::hex(n)
}
