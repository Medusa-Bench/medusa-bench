// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared bits of the S5b test helper executables (see `src/bin`).

/// Value of `--flag <value>` in this process's arguments, if present.
pub fn arg_value(flag: &str) -> Option<std::ffi::OsString> {
    let mut it = std::env::args_os().skip(1);
    while let Some(a) = it.next() {
        if a == flag {
            return it.next();
        }
    }
    None
}

/// True when the bare flag is present.
pub fn has_flag(flag: &str) -> bool {
    std::env::args_os().skip(1).any(|a| a == flag)
}
