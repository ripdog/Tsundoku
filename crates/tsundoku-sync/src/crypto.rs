//! Keys, envelopes and signatures.
//!
//! - Content is sealed with XChaCha20-Poly1305 under subkeys of a 256-bit vault key
//!   (HKDF-SHA-512). Every envelope carries a suite id and key id.
//! - Identities (devices and the relay) sign with ML-DSA-87 and ECDSA P-384 together;
//!   both signatures must verify.
//! - Devices prove to the relay that they hold the vault key with HMAC-SHA-512 under a
//!   separate subkey (the relay auth key), over the TLS session binding.
//!
//! Nothing here relies on X25519, Ed25519 or P-256.

use crate::SyncError;
use aws_lc_rs::digest::{SHA512, digest};
use aws_lc_rs::hkdf::{HKDF_SHA512, KeyType, Salt};
use aws_lc_rs::hmac;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::{
    ECDSA_P384_SHA384_FIXED, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, KeyPair, ML_DSA_87,
    ML_DSA_87_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

/// Envelope suite 1: XChaCha20-Poly1305 with HKDF-SHA-512 subkeys.
const SUITE_XCHACHA: u8 = 1;
/// Identity suite 1: ML-DSA-87 with ECDSA P-384 (SHA-384, fixed-length signatures).
const SUITE_MLDSA87_P384: u8 = 1;
const NONCE_LEN: usize = 24;
const KEY_ID_LEN: usize = 8;
const HEADER_LEN: usize = 1 + KEY_ID_LEN + NONCE_LEN;

/// Fills `out` with random bytes.
pub fn random_bytes(out: &mut [u8]) -> Result<(), SyncError> {
    SystemRandom::new()
        .fill(out)
        .map_err(|_| SyncError::Crypto("the system random generator failed"))
}

struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf(secret: &[u8], info: &str, out: &mut [u8]) -> Result<(), SyncError> {
    Salt::new(HKDF_SHA512, b"")
        .extract(secret)
        .expand(&[info.as_bytes()], Len(out.len()))
        .and_then(|okm| okm.fill(out))
        .map_err(|_| SyncError::Crypto("key derivation failed"))
}

/// Identifies a vault key without revealing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyId(pub [u8; KEY_ID_LEN]);

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

/// The 256-bit symmetric key every device of a vault shares.
pub struct VaultKey {
    secret: Zeroizing<[u8; 32]>,
    content: Zeroizing<[u8; 32]>,
    blob_ids: Zeroizing<[u8; 64]>,
    relay_auth: Zeroizing<[u8; 32]>,
    id: KeyId,
}

impl fmt::Debug for VaultKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VaultKey({})", self.id)
    }
}

impl VaultKey {
    /// A new random key.
    pub fn generate() -> Result<Self, SyncError> {
        let mut secret = Zeroizing::new([0u8; 32]);
        random_bytes(secret.as_mut())?;
        Self::from_bytes(&secret)
    }

    /// Rebuilds a key from its 32 bytes.
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self, SyncError> {
        let secret = Zeroizing::new(*bytes);
        let mut content = Zeroizing::new([0u8; 32]);
        hkdf(
            secret.as_ref(),
            "tsundoku vault content key v1",
            content.as_mut(),
        )?;
        let mut blob_ids = Zeroizing::new([0u8; 64]);
        hkdf(
            secret.as_ref(),
            "tsundoku vault blob id key v1",
            blob_ids.as_mut(),
        )?;
        let mut relay_auth = Zeroizing::new([0u8; 32]);
        hkdf(
            secret.as_ref(),
            "tsundoku vault relay auth key v1",
            relay_auth.as_mut(),
        )?;
        let mut id = [0u8; KEY_ID_LEN];
        hkdf(secret.as_ref(), "tsundoku vault key id v1", &mut id)?;
        Ok(Self {
            secret,
            content,
            blob_ids,
            relay_auth,
            id: KeyId(id),
        })
    }

    /// The raw key, for keeping it in a key store or pairing code.
    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        self.secret.clone()
    }

    /// Public identifier of this key.
    pub fn id(&self) -> KeyId {
        self.id
    }

    /// Encrypts `plaintext`, binding it to `context` (which must be given again to open it).
    pub fn seal(&self, context: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, SyncError> {
        seal_with(&self.content, self.id, context, plaintext)
    }

    /// Decrypts an envelope made by [`VaultKey::seal`] with the same context.
    pub fn open(&self, context: &[u8], envelope: &[u8]) -> Result<Vec<u8>, SyncError> {
        open_with(&self.content, self.id, context, envelope)
    }

    /// The relay auth key: given to the relay when a device claims it, so the relay can
    /// check [`VaultKey::membership_proof`]s. It is a one-way subkey, so the relay learns
    /// nothing that opens content.
    pub fn relay_auth_key(&self) -> RelayAuthKey {
        RelayAuthKey(self.relay_auth.clone())
    }

    /// Proves to the relay that `device` holds this vault key, for the TLS session with
    /// exporter value `binding` (so the proof cannot be replayed in another session).
    pub fn membership_proof(&self, binding: &[u8; 32], device: &Fingerprint) -> MembershipProof {
        self.relay_auth_key().prove(binding, device)
    }

    /// The relay's name for a blob: a keyed hash of its content hash, so the relay
    /// cannot tell whether two vaults hold the same chapter.
    pub fn blob_id(&self, content_hash: &str) -> BlobId {
        let key = hmac::Key::new(hmac::HMAC_SHA512, self.blob_ids.as_ref());
        let tag = hmac::sign(&key, content_hash.as_bytes());
        let mut id = [0u8; 32];
        id.copy_from_slice(&tag.as_ref()[..32]);
        BlobId(id)
    }
}

/// The key a relay checks vault membership proofs with (see [`VaultKey::relay_auth_key`]).
#[derive(Clone)]
pub struct RelayAuthKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for RelayAuthKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RelayAuthKey(..)")
    }
}

impl RelayAuthKey {
    /// Rebuilds a key from its 32 bytes, as the relay stored them.
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self(Zeroizing::new(*bytes))
    }

    /// The raw key, for the relay to store.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn hmac_key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA512, self.0.as_ref())
    }

    fn prove(&self, binding: &[u8; 32], device: &Fingerprint) -> MembershipProof {
        let tag = hmac::sign(&self.hmac_key(), &proof_message(binding, device));
        let mut proof = [0u8; 64];
        proof.copy_from_slice(tag.as_ref());
        MembershipProof(proof)
    }

    /// Checks a proof made by [`VaultKey::membership_proof`] (in constant time).
    pub fn verify(
        &self,
        binding: &[u8; 32],
        device: &Fingerprint,
        proof: &MembershipProof,
    ) -> Result<(), SyncError> {
        hmac::verify(&self.hmac_key(), &proof_message(binding, device), &proof.0)
            .map_err(|_| SyncError::BadSignature)
    }
}

fn proof_message(binding: &[u8; 32], device: &Fingerprint) -> Vec<u8> {
    let mut message = b"tsundoku vault membership v1\0".to_vec();
    message.extend_from_slice(binding);
    message.extend_from_slice(&device.0);
    message
}

/// A device's proof that it holds the vault key, for one session.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MembershipProof(#[serde(with = "serde_bytes")] pub [u8; 64]);

impl fmt::Debug for MembershipProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MembershipProof(..)")
    }
}

/// A blob's name on the relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlobId(#[serde(with = "serde_bytes")] pub [u8; 32]);

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

fn aad(suite: u8, key_id: KeyId, context: &[u8]) -> Vec<u8> {
    let mut aad = b"tsundoku envelope v1\0".to_vec();
    aad.push(suite);
    aad.extend_from_slice(&key_id.0);
    aad.extend_from_slice(context);
    aad
}

fn seal_with(
    key: &[u8; 32],
    key_id: KeyId,
    context: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, SyncError> {
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| SyncError::Crypto("bad content key length"))?;
    let mut nonce = [0u8; NONCE_LEN];
    random_bytes(&mut nonce)?;
    let aad = aad(SUITE_XCHACHA, key_id, context);
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| SyncError::Crypto("encryption failed"))?;
    let mut envelope = Vec::with_capacity(HEADER_LEN + sealed.len());
    envelope.push(SUITE_XCHACHA);
    envelope.extend_from_slice(&key_id.0);
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&sealed);
    Ok(envelope)
}

fn open_with(
    key: &[u8; 32],
    key_id: KeyId,
    context: &[u8],
    envelope: &[u8],
) -> Result<Vec<u8>, SyncError> {
    if envelope.len() < HEADER_LEN {
        return Err(SyncError::Crypto("envelope is too short"));
    }
    let (suite, rest) = (envelope[0], &envelope[1..]);
    if suite != SUITE_XCHACHA {
        return Err(SyncError::UnsupportedSuite(suite));
    }
    let (found_id, rest) = rest.split_at(KEY_ID_LEN);
    if found_id != key_id.0 {
        return Err(SyncError::WrongKey);
    }
    let (nonce, sealed) = rest.split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce
        .try_into()
        .map_err(|_| SyncError::Crypto("bad nonce"))?;
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| SyncError::Crypto("bad content key length"))?;
    let aad = aad(suite, key_id, context);
    cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: sealed,
                aad: &aad,
            },
        )
        .map_err(|_| SyncError::Crypto("an envelope failed authentication"))
}

/// Wraps a vault key under a passphrase (Argon2id), for recovery when every device is lost.
pub fn wrap_with_passphrase(vault: &VaultKey, passphrase: &str) -> Result<Vec<u8>, SyncError> {
    wrap_with_params(vault, passphrase, RecoveryParams::CURRENT)
}

fn wrap_with_params(
    vault: &VaultKey,
    passphrase: &str,
    params: RecoveryParams,
) -> Result<Vec<u8>, SyncError> {
    let mut salt = [0u8; 16];
    random_bytes(&mut salt)?;
    let key = passphrase_key(passphrase, &salt, params)?;
    let sealed = seal_with(
        &key,
        KeyId([0; KEY_ID_LEN]),
        b"recovery",
        vault.to_bytes().as_ref(),
    )?;
    let wrapped = RecoveryBlob {
        params,
        salt: salt.to_vec(),
        sealed,
    };
    cbor(&wrapped)
}

/// Opens a recovery blob made by [`wrap_with_passphrase`].
pub fn unwrap_with_passphrase(blob: &[u8], passphrase: &str) -> Result<VaultKey, SyncError> {
    let wrapped: RecoveryBlob = from_cbor(blob)?;
    let key = passphrase_key(passphrase, &wrapped.salt, wrapped.params)?;
    let bytes = open_with(&key, KeyId([0; KEY_ID_LEN]), b"recovery", &wrapped.sealed)
        .map_err(|_| SyncError::WrongPassphrase)?;
    let bytes = Zeroizing::new(
        <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| SyncError::WrongPassphrase)?,
    );
    VaultKey::from_bytes(&bytes)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct RecoveryParams {
    memory_kib: u32,
    iterations: u32,
    lanes: u32,
}

impl RecoveryParams {
    /// Argon2id, 256 MiB, 3 passes: a passphrase guess costs real memory and time.
    const CURRENT: Self = Self {
        memory_kib: 256 * 1024,
        iterations: 3,
        lanes: 1,
    };
}

#[derive(Serialize, Deserialize)]
struct RecoveryBlob {
    params: RecoveryParams,
    #[serde(with = "serde_bytes")]
    salt: Vec<u8>,
    #[serde(with = "serde_bytes")]
    sealed: Vec<u8>,
}

fn passphrase_key(
    passphrase: &str,
    salt: &[u8],
    params: RecoveryParams,
) -> Result<Zeroizing<[u8; 32]>, SyncError> {
    // Refuse parameters far beyond what we write, so a forged blob can't exhaust memory.
    if params.memory_kib > 1024 * 1024 || params.iterations > 16 || params.lanes > 8 {
        return Err(SyncError::Crypto("recovery parameters are out of range"));
    }
    let argon = argon2::Argon2::new(
        argon2::Algorithm::Argon2id,
        argon2::Version::V0x13,
        argon2::Params::new(params.memory_kib, params.iterations, params.lanes, Some(32))
            .map_err(|_| SyncError::Crypto("bad recovery parameters"))?,
    );
    let mut key = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|_| SyncError::Crypto("passphrase hashing failed"))?;
    Ok(key)
}

// ----- Identities -----

/// A public identity: an ML-DSA-87 key and an ECDSA P-384 key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicIdentity {
    suite: u8,
    #[serde(with = "serde_bytes")]
    ml_dsa: Vec<u8>,
    #[serde(with = "serde_bytes")]
    ecdsa: Vec<u8>,
}

impl fmt::Debug for PublicIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicIdentity({})", self.fingerprint())
    }
}

/// Short, stable name for an identity: SHA-512 of its keys, cut to 256 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Fingerprint(#[serde(with = "serde_bytes")] pub [u8; 32]);

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl Fingerprint {
    /// The first characters, enough for people to tell devices apart.
    pub fn short(&self) -> String {
        hex(&self.0[..6])
    }

    /// Parses the hex form (or a prefix of at least 8 characters, see [`Fingerprint::matches`]).
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = unhex(text)?;
        Some(Self(bytes.try_into().ok()?))
    }

    /// Whether `prefix` (hex) starts this fingerprint.
    pub fn matches(&self, prefix: &str) -> bool {
        prefix.len() >= 8 && hex(&self.0).starts_with(&prefix.to_ascii_lowercase())
    }
}

impl PublicIdentity {
    /// The identity's fingerprint.
    pub fn fingerprint(&self) -> Fingerprint {
        let mut input = vec![self.suite];
        for key in [&self.ml_dsa, &self.ecdsa] {
            input.extend_from_slice(&(key.len() as u32).to_be_bytes());
            input.extend_from_slice(key);
        }
        let hash = digest(&SHA512, &input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&hash.as_ref()[..32]);
        Fingerprint(out)
    }

    /// Checks a signature made by [`Identity::sign`] with the same `purpose`.
    /// Both component signatures must verify.
    pub fn verify(
        &self,
        purpose: &str,
        message: &[u8],
        signature: &Signature,
    ) -> Result<(), SyncError> {
        if self.suite != SUITE_MLDSA87_P384 || signature.suite != self.suite {
            return Err(SyncError::UnsupportedSuite(signature.suite));
        }
        let message = signed_message(purpose, message);
        UnparsedPublicKey::new(&ML_DSA_87, &self.ml_dsa)
            .verify(&message, &signature.ml_dsa)
            .map_err(|_| SyncError::BadSignature)?;
        UnparsedPublicKey::new(&ECDSA_P384_SHA384_FIXED, &self.ecdsa)
            .verify(&message, &signature.ecdsa)
            .map_err(|_| SyncError::BadSignature)?;
        Ok(())
    }
}

/// A composite signature.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    suite: u8,
    #[serde(with = "serde_bytes")]
    ml_dsa: Vec<u8>,
    #[serde(with = "serde_bytes")]
    ecdsa: Vec<u8>,
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Signature(..)")
    }
}

/// Domain separation: a signature for one purpose never verifies for another.
fn signed_message(purpose: &str, message: &[u8]) -> Vec<u8> {
    let mut out = b"tsundoku signature v1\0".to_vec();
    out.extend_from_slice(purpose.as_bytes());
    out.push(0);
    out.extend_from_slice(message);
    out
}

/// A private identity (a device's or the relay's).
pub struct Identity {
    ml_dsa: PqdsaKeyPair,
    ecdsa: EcdsaKeyPair,
    secret: IdentitySecret,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Identity({})", self.public().fingerprint())
    }
}

/// The private parts of an identity, as stored.
#[derive(Clone, Serialize, Deserialize)]
pub struct IdentitySecret {
    suite: u8,
    #[serde(with = "serde_bytes")]
    ml_dsa_seed: Vec<u8>,
    #[serde(with = "serde_bytes")]
    ecdsa_pkcs8: Vec<u8>,
}

impl Drop for IdentitySecret {
    fn drop(&mut self) {
        self.ml_dsa_seed.zeroize();
        self.ecdsa_pkcs8.zeroize();
    }
}

impl Identity {
    /// A new random identity.
    pub fn generate() -> Result<Self, SyncError> {
        let mut seed = vec![0u8; 32];
        random_bytes(&mut seed)?;
        let ecdsa =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &SystemRandom::new())
                .map_err(|_| SyncError::Crypto("ECDSA key generation failed"))?;
        Self::from_secret(IdentitySecret {
            suite: SUITE_MLDSA87_P384,
            ml_dsa_seed: seed,
            ecdsa_pkcs8: ecdsa.as_ref().to_vec(),
        })
    }

    /// Rebuilds an identity from its stored secret.
    pub fn from_secret(secret: IdentitySecret) -> Result<Self, SyncError> {
        if secret.suite != SUITE_MLDSA87_P384 {
            return Err(SyncError::UnsupportedSuite(secret.suite));
        }
        let ml_dsa = PqdsaKeyPair::from_seed(&ML_DSA_87_SIGNING, &secret.ml_dsa_seed)
            .map_err(|_| SyncError::Crypto("bad ML-DSA seed"))?;
        let ecdsa = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &secret.ecdsa_pkcs8)
            .map_err(|_| SyncError::Crypto("bad ECDSA key"))?;
        Ok(Self {
            ml_dsa,
            ecdsa,
            secret,
        })
    }

    /// The private parts, for storing.
    pub fn secret(&self) -> &IdentitySecret {
        &self.secret
    }

    /// The public half.
    pub fn public(&self) -> PublicIdentity {
        PublicIdentity {
            suite: SUITE_MLDSA87_P384,
            ml_dsa: self.ml_dsa.public_key().as_ref().to_vec(),
            ecdsa: self.ecdsa.public_key().as_ref().to_vec(),
        }
    }

    /// Signs `message` for `purpose` with both keys.
    pub fn sign(&self, purpose: &str, message: &[u8]) -> Result<Signature, SyncError> {
        let message = signed_message(purpose, message);
        let mut ml_dsa = vec![0u8; ML_DSA_87_SIGNING.signature_len()];
        let length = self
            .ml_dsa
            .sign(&message, &mut ml_dsa)
            .map_err(|_| SyncError::Crypto("ML-DSA signing failed"))?;
        ml_dsa.truncate(length);
        let ecdsa = self
            .ecdsa
            .sign(&SystemRandom::new(), &message)
            .map_err(|_| SyncError::Crypto("ECDSA signing failed"))?;
        Ok(Signature {
            suite: SUITE_MLDSA87_P384,
            ml_dsa,
            ecdsa: ecdsa.as_ref().to_vec(),
        })
    }
}

// ----- Helpers -----

/// How the relay stores an enrolment ticket: never the ticket itself.
pub fn ticket_hash(ticket: &[u8; 16]) -> [u8; 32] {
    let hash = digest(
        &SHA512,
        &[b"tsundoku ticket v1\0".as_slice(), ticket].concat(),
    );
    let mut out = [0u8; 32];
    out.copy_from_slice(&hash.as_ref()[..32]);
    out
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Encodes a value as CBOR.
pub fn cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, SyncError> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).map_err(|e| SyncError::Encoding(e.to_string()))?;
    Ok(out)
}

/// Decodes CBOR.
pub fn from_cbor<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, SyncError> {
    ciborium::from_reader(bytes).map_err(|e| SyncError::Encoding(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelopes_round_trip_and_bind_their_context() {
        let key = VaultKey::generate().unwrap();
        let sealed = key.seal(b"op:a:1", b"hello").unwrap();
        assert_eq!(key.open(b"op:a:1", &sealed).unwrap(), b"hello");
        assert!(
            key.open(b"op:a:2", &sealed).is_err(),
            "context is authenticated"
        );

        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(key.open(b"op:a:1", &tampered).is_err());

        let other = VaultKey::generate().unwrap();
        assert!(matches!(
            other.open(b"op:a:1", &sealed),
            Err(SyncError::WrongKey)
        ));
    }

    #[test]
    fn vault_keys_rebuild_from_bytes() {
        let key = VaultKey::generate().unwrap();
        let again = VaultKey::from_bytes(&key.to_bytes()).unwrap();
        assert_eq!(key.id(), again.id());
        assert_eq!(key.blob_id("abc"), again.blob_id("abc"));
        assert_ne!(key.blob_id("abc"), key.blob_id("abd"));
        let sealed = key.seal(b"x", b"data").unwrap();
        assert_eq!(again.open(b"x", &sealed).unwrap(), b"data");
    }

    #[test]
    fn membership_proofs_need_the_vault_key_and_bind_the_session() {
        let key = VaultKey::generate().unwrap();
        let auth = key.relay_auth_key();
        let device = Fingerprint([4; 32]);
        let proof = key.membership_proof(&[1; 32], &device);
        auth.verify(&[1; 32], &device, &proof).unwrap();
        assert!(
            auth.verify(&[2; 32], &device, &proof).is_err(),
            "other session"
        );
        assert!(
            auth.verify(&[1; 32], &Fingerprint([5; 32]), &proof)
                .is_err(),
            "other device"
        );
        let other = VaultKey::generate().unwrap();
        assert!(
            auth.verify(
                &[1; 32],
                &device,
                &other.membership_proof(&[1; 32], &device)
            )
            .is_err()
        );
        assert_ne!(
            auth.as_bytes(),
            &*key.to_bytes(),
            "the relay never gets the vault key"
        );
    }

    #[test]
    fn composite_signatures_verify_only_for_their_purpose_and_key() {
        let identity = Identity::generate().unwrap();
        let public = identity.public();
        let signature = identity.sign("relay auth", b"transcript").unwrap();
        public
            .verify("relay auth", b"transcript", &signature)
            .unwrap();
        assert!(
            public
                .verify("device auth", b"transcript", &signature)
                .is_err()
        );
        assert!(public.verify("relay auth", b"other", &signature).is_err());

        let other = Identity::generate().unwrap().public();
        assert!(
            other
                .verify("relay auth", b"transcript", &signature)
                .is_err()
        );

        // Both halves must verify: a valid ML-DSA signature with a broken ECDSA one fails.
        let mut broken = signature.clone();
        broken.ecdsa[10] ^= 1;
        assert!(public.verify("relay auth", b"transcript", &broken).is_err());
        let mut broken = signature;
        broken.ml_dsa[10] ^= 1;
        assert!(public.verify("relay auth", b"transcript", &broken).is_err());
    }

    #[test]
    fn identities_rebuild_from_their_secret() {
        let identity = Identity::generate().unwrap();
        let secret = from_cbor::<IdentitySecret>(&cbor(identity.secret()).unwrap()).unwrap();
        let again = Identity::from_secret(secret).unwrap();
        assert_eq!(identity.public(), again.public());
        let fingerprint = identity.public().fingerprint();
        assert_eq!(
            Fingerprint::parse(&fingerprint.to_string()),
            Some(fingerprint)
        );
        assert!(fingerprint.matches(&fingerprint.to_string()[..10]));
        assert!(!fingerprint.matches(&fingerprint.to_string()[..4]));
    }

    #[test]
    fn recovery_blobs_need_the_passphrase() {
        let key = VaultKey::generate().unwrap();
        // Light parameters keep the test quick; the format records them.
        let light = RecoveryParams {
            memory_kib: 1024,
            iterations: 1,
            lanes: 1,
        };
        let blob = wrap_with_params(&key, "correct horse battery staple", light).unwrap();
        let back = unwrap_with_passphrase(&blob, "correct horse battery staple").unwrap();
        assert_eq!(back.id(), key.id());
        assert!(matches!(
            unwrap_with_passphrase(&blob, "wrong"),
            Err(SyncError::WrongPassphrase)
        ));
    }
}
