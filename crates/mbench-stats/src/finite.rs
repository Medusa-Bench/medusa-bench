// SPDX-License-Identifier: GPL-3.0-or-later
//! SEC-F8: every serialized stat is a finite `f64`. Building, serializing and
//! deserializing a non-finite value are all errors (serde_json would otherwise
//! write NaN as `null`).

use serde::de::Error as _;
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Finite(f64);

impl Finite {
    /// `None` for NaN and the infinities.
    pub fn new(v: f64) -> Option<Finite> {
        v.is_finite().then_some(Finite(v))
    }
    pub fn get(self) -> f64 {
        self.0
    }
}

impl Serialize for Finite {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.0.is_finite() {
            return Err(S::Error::custom("non-finite stat"));
        }
        s.serialize_f64(self.0)
    }
}

impl<'de> Deserialize<'de> for Finite {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = f64::deserialize(d)?;
        Finite::new(v).ok_or_else(|| D::Error::custom("non-finite number"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_is_refused_everywhere() {
        assert!(Finite::new(f64::NAN).is_none() && Finite::new(f64::INFINITY).is_none());
        assert_eq!(serde_json::to_string(&Finite::new(1.5).unwrap()).unwrap(), "1.5");
        assert!(serde_json::to_string(&Finite(f64::NAN)).is_err());
        assert!(serde_json::from_str::<Finite>("1e309").is_err());
        assert!(serde_json::from_str::<Finite>("null").is_err());
    }
}
