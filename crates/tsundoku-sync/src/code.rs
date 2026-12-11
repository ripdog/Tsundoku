//! Codes that let a device join a vault.
//!
//! - A **setup code** comes from the relay (`tsundoku-relay invite`). It enrols one device
//!   but carries no vault key: the first device creates the vault, and a later one can
//!   only recover it with the recovery passphrase.
//! - A **pairing code** comes from a device already in the vault. It also carries the
//!   vault key, so it must be passed on in person (QR code, or copied between your own
//!   machines) and never posted anywhere.
//!
//! Both pin the relay's identity, so a device never needs to trust a TLS certificate.

use crate::SyncError;
use crate::crypto::{Fingerprint, from_cbor};
use aws_lc_rs::digest::{SHA512, digest};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

const PREFIX: &str = "tsundoku1-";
const CHECKSUM_LEN: usize = 4;

/// A setup or pairing code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinCode {
    /// Relay address, `host:port`.
    pub relay: String,
    /// The relay identity to expect.
    pub relay_fingerprint: Fingerprint,
    /// One-time enrolment ticket.
    #[serde(with = "serde_bytes")]
    pub ticket: [u8; 16],
    /// The vault key, in pairing codes only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_key"
    )]
    pub vault_key: Option<[u8; 32]>,
}

impl Drop for JoinCode {
    fn drop(&mut self) {
        if let Some(key) = &mut self.vault_key {
            key.zeroize();
        }
    }
}

impl fmt::Debug for JoinCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinCode")
            .field("relay", &self.relay)
            .field("relay_fingerprint", &self.relay_fingerprint)
            .field("vault_key", &self.vault_key.map(|_| "…"))
            .finish_non_exhaustive()
    }
}

impl JoinCode {
    /// Whether this code carries the vault key (a pairing code, not a setup code).
    pub fn is_pairing(&self) -> bool {
        self.vault_key.is_some()
    }

    /// The text form, `tsundoku1-…`.
    pub fn encode(&self) -> Result<Zeroizing<String>, SyncError> {
        let mut bytes = Zeroizing::new(crate::crypto::cbor(self)?);
        let checksum = digest(&SHA512, &bytes);
        bytes.extend_from_slice(&checksum.as_ref()[..CHECKSUM_LEN]);
        Ok(Zeroizing::new(format!(
            "{PREFIX}{}",
            URL_SAFE_NO_PAD.encode(&*bytes)
        )))
    }

    /// Parses the text form. Whitespace (from copying or line wrapping) is ignored.
    pub fn decode(text: &str) -> Result<Self, SyncError> {
        let text: Zeroizing<String> =
            Zeroizing::new(text.chars().filter(|c| !c.is_whitespace()).collect());
        let body = text
            .strip_prefix(PREFIX)
            .ok_or(SyncError::BadCode("it does not start with tsundoku1-"))?;
        let bytes =
            Zeroizing::new(URL_SAFE_NO_PAD.decode(body).map_err(|_| {
                SyncError::BadCode("it is not complete; check it was copied whole")
            })?);
        if bytes.len() <= CHECKSUM_LEN {
            return Err(SyncError::BadCode("it is too short"));
        }
        let (payload, checksum) = bytes.split_at(bytes.len() - CHECKSUM_LEN);
        if &digest(&SHA512, payload).as_ref()[..CHECKSUM_LEN] != checksum {
            return Err(SyncError::BadCode("it has a typo or was cut short"));
        }
        from_cbor(payload).map_err(|_| SyncError::BadCode("it is from a newer Tsundoku"))
    }
}

mod optional_key {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        key: &Option<[u8; 32]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match key {
            Some(key) => serializer.serialize_bytes(key),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<[u8; 32]>, D::Error> {
        let bytes: Option<serde_bytes::ByteBuf> = Option::deserialize(deserializer)?;
        bytes
            .map(|bytes| {
                <[u8; 32]>::try_from(bytes.as_slice())
                    .map_err(|_| serde::de::Error::custom("vault key must be 32 bytes"))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(vault_key: Option<[u8; 32]>) -> JoinCode {
        JoinCode {
            relay: "relay.example:7443".to_string(),
            relay_fingerprint: Fingerprint([7; 32]),
            ticket: [9; 16],
            vault_key,
        }
    }

    #[test]
    fn codes_round_trip() {
        for original in [code(None), code(Some([3; 32]))] {
            let text = original.encode().unwrap();
            assert!(text.starts_with(PREFIX));
            let wrapped = format!("{}\n  {}", &text[..20], &text[20..]);
            assert_eq!(JoinCode::decode(&wrapped).unwrap(), original);
        }
        assert!(code(Some([3; 32])).is_pairing());
        assert!(!code(None).is_pairing());
    }

    #[test]
    fn typos_are_caught() {
        let text = code(Some([3; 32])).encode().unwrap();
        let mut chars: Vec<char> = text.chars().collect();
        let last = chars.len() - 5;
        chars[last] = if chars[last] == 'A' { 'B' } else { 'A' };
        let typo: String = chars.into_iter().collect();
        assert!(matches!(
            JoinCode::decode(&typo),
            Err(SyncError::BadCode(_))
        ));
        assert!(JoinCode::decode(&text[..text.len() - 3]).is_err());
        assert!(JoinCode::decode("hello").is_err());
    }
}
