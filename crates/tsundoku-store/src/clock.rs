//! Device identity and hybrid logical clocks.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

/// Random identifier of one installation of Tsundoku.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    /// Generates a new random device id.
    pub fn generate() -> Self {
        Self(uuid::Uuid::new_v4().simple().to_string())
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn from_stored(id: String) -> Self {
        Self(id)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Hybrid logical clock timestamp: wall time, a counter for events in the same
/// millisecond, and the device as a final tie-breaker, so every timestamp is
/// unique and all devices agree on their order.
///
/// Serialises to a fixed-width string whose lexical order equals timestamp
/// order, so SQL can compare stored timestamps directly.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hlc {
    /// Milliseconds since the Unix epoch.
    pub wall_ms: u64,
    /// Events within the same millisecond.
    pub counter: u32,
    /// Device that produced the timestamp.
    pub device: DeviceId,
}

impl Hlc {
    /// The next timestamp for `device` after `last`, given the current wall time.
    pub(crate) fn next(last: Option<&Hlc>, device: &DeviceId, now_ms: u64) -> Hlc {
        match last {
            Some(last) if last.wall_ms >= now_ms => Hlc {
                wall_ms: last.wall_ms,
                counter: last.counter + 1,
                device: device.clone(),
            },
            _ => Hlc {
                wall_ms: now_ms,
                counter: 0,
                device: device.clone(),
            },
        }
    }

    /// Current wall time in milliseconds.
    pub(crate) fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0)
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:016x}-{:08x}-{}",
            self.wall_ms, self.counter, self.device
        )
    }
}

impl FromStr for Hlc {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.splitn(3, '-');
        let (Some(wall), Some(counter), Some(device)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(format!("malformed clock timestamp: {s}"));
        };
        Ok(Hlc {
            wall_ms: u64::from_str_radix(wall, 16).map_err(|e| format!("{s}: {e}"))?,
            counter: u32::from_str_radix(counter, 16).map_err(|e| format!("{s}: {e}"))?,
            device: DeviceId(device.to_string()),
        })
    }
}

impl Serialize for Hlc {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hlc {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str) -> DeviceId {
        DeviceId(name.to_string())
    }

    #[test]
    fn next_advances_with_wall_time_and_counts_within_a_millisecond() {
        let a = device("a");
        let first = Hlc::next(None, &a, 1000);
        assert_eq!((first.wall_ms, first.counter), (1000, 0));

        let same_ms = Hlc::next(Some(&first), &a, 1000);
        assert_eq!((same_ms.wall_ms, same_ms.counter), (1000, 1));

        // A clock that went backwards still moves forward.
        let behind = Hlc::next(Some(&same_ms), &a, 900);
        assert_eq!((behind.wall_ms, behind.counter), (1000, 2));
        assert!(behind > same_ms);

        let later = Hlc::next(Some(&behind), &a, 2000);
        assert_eq!((later.wall_ms, later.counter), (2000, 0));
    }

    #[test]
    fn text_form_round_trips_and_sorts_like_timestamps() {
        let stamps = [
            Hlc {
                wall_ms: 5,
                counter: 2,
                device: device("b"),
            },
            Hlc {
                wall_ms: 5,
                counter: 10,
                device: device("a"),
            },
            Hlc {
                wall_ms: 300,
                counter: 0,
                device: device("a"),
            },
            Hlc {
                wall_ms: 300,
                counter: 0,
                device: device("b"),
            },
        ];
        for pair in stamps.windows(2) {
            assert!(pair[0] < pair[1]);
            assert!(pair[0].to_string() < pair[1].to_string());
        }
        for stamp in &stamps {
            assert_eq!(&stamp.to_string().parse::<Hlc>().unwrap(), stamp);
        }
        assert!("nonsense".parse::<Hlc>().is_err());
    }
}
