//! Small value types shared across the API.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Identifier (EID) of a device on the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceEid(u32);

/// Identifier (EID) of a meter on the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeterEid(u32);

/// Implement `get`, `From<u32>` and `Display` for an EID newtype.
macro_rules! eid_impls {
    ($($name:ident),+) => {$(
        impl $name {
            /// The raw identifier.
            #[inline]
            #[must_use = "returns the raw identifier without side effects"]
            pub const fn get(self) -> u32 {
                self.0
            }
        }

        impl From<u32> for $name {
            #[inline]
            fn from(value: u32) -> Self {
                Self(value)
            }
        }

        impl fmt::Display for $name {
            #[inline]
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    )+};
}

eid_impls!(DeviceEid, MeterEid);

/// A whole percentage from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Percent(u8);

impl Percent {
    /// Create a percentage.
    ///
    /// # Arguments
    ///
    /// * `value` - Percentage from 0 to 100.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] when `value` is over 100.
    #[inline]
    pub fn new(value: u8) -> Result<Self> {
        if value > 100 {
            return Err(Error::InvalidInput(format!(
                "percentage {value} is over 100"
            )));
        }
        Ok(Self(value))
    }

    /// The percentage as a number from 0 to 100.
    #[inline]
    #[must_use = "returns the percentage as a number without side effects"]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Percent {
    type Error = Error;

    #[inline]
    fn try_from(value: u8) -> Result<Self> {
        Self::new(value)
    }
}

impl From<Percent> for u8 {
    #[inline]
    fn from(value: Percent) -> Self {
        value.0
    }
}

impl fmt::Display for Percent {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0)
    }
}

/// Whether a device is switched on.
#[expect(clippy::exhaustive_enums, reason = "a device is either on or off")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PowerState {
    /// Switched on.
    On,
    /// Switched off.
    Off,
}

crate::open_enum::open_enum! {
    /// What a meter or meter-backed total measures.
    pub enum MeasurementType {
        /// Energy produced by the inverters.
        Production = "production",
        /// Load with production netted off: positive imports, negative exports.
        NetConsumption = "net-consumption",
        /// Load alone, production excluded.
        TotalConsumption = "total-consumption",
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::zero(0, true)]
    #[case::hundred(100, true)]
    #[case::over(101, false)]
    fn percent_bounds(#[case] value: u8, #[case] ok: bool) {
        let decoded = serde_json::from_str::<Percent>(&value.to_string());
        assert_eq!(decoded.is_ok(), ok, "{decoded:?}");
        let result = Percent::new(value);
        if ok {
            assert_eq!(result.expect("in range").get(), value);
        } else {
            assert!(matches!(result, Err(Error::InvalidInput(_))));
        }
    }

    #[test]
    fn eid_serde_is_transparent() {
        let eid = DeviceEid::from(553_648_384);
        assert_eq!(
            serde_json::to_string(&eid).expect("serializes"),
            "553648384"
        );
        let back: DeviceEid = serde_json::from_str("553648384").expect("deserializes");
        assert_eq!(back, eid);
    }
}
