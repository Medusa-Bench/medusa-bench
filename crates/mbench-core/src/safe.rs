// SPDX-License-Identifier: GPL-3.0-or-later
//! SR3: shareable structs hold no free `String`. Every string that can reach a
//! shareable output is a [`SafeStr`], which can only be built through a
//! per-kind validator regex.

use regex::Regex;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::OnceLock;

/// The validator a [`SafeStr`] was checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Version-like: `v1.3.1-amd-rc.1`, `0.9.5-final (90d9568)`, `1.0.2.1`.
    Version,
    /// Git branch name.
    Branch,
    /// Short token: a channel, an ini value, an env literal.
    Token,
    /// 40- or 64-char hex digest, or a short hex prefix.
    Hex,
    /// Hardware model name (GPU / CPU), printable ASCII without path chars.
    Model,
    /// An ini or env key name.
    Key,
    /// A model-like field read from an import, share code or run input (no `@`).
    ImportModel,
    /// A tracing target: `larp_gpu::host` (at most 64 characters).
    Target,
    /// A calendar date `YYYY-MM-DD`.
    Date,
    /// A schema id such as `mbench-windows/1`.
    Schema,
}

fn re(kind: Kind) -> &'static Regex {
    static V: OnceLock<[Regex; 10]> = OnceLock::new();
    let all = V.get_or_init(|| {
        [
            Regex::new(r"^[0-9A-Za-z][0-9A-Za-z.+_-]{0,47}( \([0-9A-Za-z.+_-]{1,24}\))?$").unwrap(),
            Regex::new(r"^[0-9A-Za-z][0-9A-Za-z._/-]{0,99}$").unwrap(),
            Regex::new(r"^[0-9A-Za-z._+-]{0,32}$").unwrap(),
            Regex::new(r"^[0-9a-f]{4,64}$").unwrap(),
            Regex::new(r"^[0-9A-Za-z][0-9A-Za-z ()@.+_-]{0,95}$").unwrap(),
            Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$").unwrap(),
            Regex::new(r"^[0-9A-Za-z][0-9A-Za-z ()+._-]{0,63}$").unwrap(),
            Regex::new(r"^[a-z0-9_]+(::[a-z0-9_]+)*$").unwrap(),
            Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap(),
            Regex::new(r"^[lm]bench-[a-z]{1,16}/[0-9]{1,3}$").unwrap(),
        ]
    });
    &all[kind as usize]
}

/// A string that passed its kind's validator. The only string type allowed in
/// shareable output.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SafeStr(String);

impl SafeStr {
    /// Validate `s` against `kind`; `None` when it does not match.
    pub fn new(kind: Kind, s: &str) -> Option<SafeStr> {
        if kind == Kind::Target && s.len() > 64 {
            return None;
        }
        if re(kind).is_match(s) {
            Some(SafeStr(s.to_string()))
        } else {
            None
        }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for SafeStr {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl std::fmt::Display for SafeStr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// SR11: strip C0/C1 control characters and bidi controls from an untrusted
/// string before it is printed. Tabs become spaces; newlines are dropped.
pub fn sanitize_display(s: &str) -> String {
    s.chars()
        .filter_map(|c| {
            let u = c as u32;
            if c == '\t' {
                Some(' ')
            } else if u < 0x20 || (0x7f..=0x9f).contains(&u) || matches!(u, 0x061c | 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069) {
                // C0 / C1 controls and bidi controls.
                None
            } else {
                Some(c)
            }
        })
        .collect()
}

/// SEC-F3: bare `SafeStr` has no `Deserialize`. Each newtype below validates
/// against exactly one kind, so a deserialized value is as safe as a built one.
macro_rules! safe_newtype {
    ($(#[$m:meta])* $name:ident, $kind:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(SafeStr);

        impl $name {
            pub const KIND: Kind = $kind;
            /// Validate `s`; `None` when it does not match this kind.
            pub fn new(s: &str) -> Option<Self> {
                SafeStr::new($kind, s).map($name)
            }
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                self.0.serialize(s)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                $name::new(&s).ok_or_else(|| D::Error::custom(concat!("not a valid ", stringify!($name))))
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

safe_newtype!(
    /// Version-like string.
    SafeVersion, Kind::Version);
safe_newtype!(
    /// Short token (channel, ini value, schema id).
    SafeToken, Kind::Token);
safe_newtype!(
    /// Hex digest or prefix.
    SafeHex, Kind::Hex);
safe_newtype!(
    /// Hardware model, produced by detect only.
    SafeModel, Kind::Model);
safe_newtype!(
    /// Hardware model read from an import (no `@`).
    SafeImportModel, Kind::ImportModel);
safe_newtype!(
    /// Ini or env key name.
    SafeKey, Kind::Key);
safe_newtype!(
    /// Git branch name.
    SafeBranch, Kind::Branch);
safe_newtype!(
    /// Tracing target.
    SafeTarget, Kind::Target);
safe_newtype!(
    /// Calendar date.
    SafeDate, Kind::Date);
safe_newtype!(
    /// Schema id (`mbench-windows/1`). Not a `SafeToken`, whose alphabet has no `/`.
    SafeSchema, Kind::Schema);

/// V1-7 (SECV17-5, -6): newtypes for `mbench-run/2` wire fields, each with
/// its own validator (no [`Kind`] entry, so the v1 kinds are unchanged).
/// Every one rejects path separators, control and bidi characters by its
/// charset, and the SafeStr ones also refuse anything containing `users`
/// in any case.
macro_rules! checked_newtype {
    ($(#[$m:meta])* $name:ident, $check:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Validate `s`; `None` when it does not match.
            pub fn new(s: &str) -> Option<Self> {
                let f: fn(&str) -> bool = $check;
                f(s).then(|| $name(s.to_string()))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                $name::new(&s).ok_or_else(|| D::Error::custom(concat!("not a valid ", stringify!($name))))
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

fn no_users(s: &str) -> bool {
    !s.to_ascii_lowercase().contains("users")
}

checked_newtype!(
    /// SECV17-5: a full SHA-256, exactly 64 lower-case hex digits. Every hash
    /// field of the v2 wire types and of the v2 share code uses it; [`SafeHex`]
    /// keeps its v1 meaning (4 to 64 digits) for v1 documents only.
    Sha256Hex,
    |s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
);
checked_newtype!(
    /// SECV17-6: a runtime profile id (`larp`): `^[a-z0-9][a-z0-9_-]{0,31}$`,
    /// never containing `users`.
    SafeProfileId,
    |s| (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        && no_users(s)
);
checked_newtype!(
    /// SECV17-6: a GPU driver version (`32.0.21025.1024`):
    /// `^[0-9A-Za-z][0-9A-Za-z._-]{0,47}$`, never containing `users`.
    SafeDriver,
    |s| (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && no_users(s)
);

#[cfg(test)]
mod tests {
    use super::*;

    /// SECV17-5/-6 negative tests: short, long, upper-case and path-like values fail.
    #[test]
    fn v2_newtypes_validate() {
        assert!(Sha256Hex::new(&"a".repeat(64)).is_some());
        for bad in ["abcd".to_string(), "a".repeat(63), "a".repeat(65), "A".repeat(64), format!("{}g", "a".repeat(63))] {
            assert!(Sha256Hex::new(&bad).is_none(), "{bad}");
            assert!(serde_json::from_value::<Sha256Hex>(serde_json::json!(bad)).is_err());
        }
        assert!(SafeProfileId::new("larp").is_some());
        for bad in ["", "Larp", "a/b", "a\\b", "users", "xUSERSx", "a b", "a\u{202e}b", "-a", &"a".repeat(33)] {
            assert!(SafeProfileId::new(bad).is_none(), "{bad:?}");
        }
        assert!(SafeDriver::new("32.0.21025.1024").is_some());
        for bad in ["", "C:\\Users\\x", "Users", "a/b", "a\u{1b}b", ".1", &"1".repeat(49)] {
            assert!(SafeDriver::new(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn validators_reject_paths() {
        assert!(SafeStr::new(Kind::Version, "0.9.5-final (90d9568)").is_some());
        assert!(SafeStr::new(Kind::Version, "v1.3.1-amd-rc.1").is_some());
        assert!(SafeStr::new(Kind::Token, "C:\\Users\\x").is_none());
        assert!(SafeStr::new(Kind::Model, "AMD Radeon RX 9070").is_some());
        assert!(SafeStr::new(Kind::Model, "a\\b").is_none());
        assert!(SafeStr::new(Kind::Branch, "release/amd-v1.3.1").is_some());
        assert!(SafeStr::new(Kind::Branch, "../x:y").is_none());
        assert!(SafeStr::new(Kind::Hex, "E95020B2").is_none());
    }

    #[test]
    fn sanitize_strips_controls_and_bidi() {
        assert_eq!(sanitize_display("a\u{1b}[31mb\u{202e}c\u{85}d\n"), "a[31mbcd");
    }
}
