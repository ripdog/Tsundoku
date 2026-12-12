//! TLS and framing shared by devices and the relay.
//!
//! TLS 1.3 only, with ML-KEM-1024 as the only key exchange: no classical-only
//! fallback and no X25519. Devices accept any certificate, because the relay is
//! authenticated by its pinned identity key signing the session binding
//! (see [`crate::protocol`]); the certificate's own signature is still checked
//! so the TLS handshake itself is sound.

use crate::SyncError;
use crate::crypto::{cbor, from_cbor};
use crate::protocol::{EXPORTER_LABEL, MAX_FRAME, MAX_HANDSHAKE_FRAME};
use futures::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{Framed, LengthDelimitedCodec};

/// The crypto provider: aws-lc-rs, restricted to ML-KEM-1024 key exchange.
pub fn provider() -> Arc<CryptoProvider> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::MLKEM1024];
    Arc::new(provider)
}

/// TLS settings for devices.
pub fn client_config() -> Result<Arc<rustls::ClientConfig>, SyncError> {
    let provider = provider();
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_error)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedElsewhere(provider)))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// TLS settings for the relay.
pub fn server_config(
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
) -> Result<Arc<rustls::ServerConfig>, SyncError> {
    let config = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_error)?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .map_err(tls_error)?;
    Ok(Arc::new(config))
}

fn tls_error(error: rustls::Error) -> SyncError {
    SyncError::Tls(error.to_string())
}

/// Accepts any certificate chain; the relay is authenticated by its identity key instead.
#[derive(Debug)]
struct PinnedElsewhere(Arc<CryptoProvider>);

impl ServerCertVerifier for PinnedElsewhere {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General(
            "TLS 1.2 is not supported".to_string(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// The session binding both sides sign: 32 bytes from the TLS exporter.
pub fn binding<D>(connection: &rustls::ConnectionCommon<D>) -> Result<[u8; 32], SyncError> {
    let mut out = [0u8; 32];
    connection
        .export_keying_material(&mut out, EXPORTER_LABEL, None)
        .map_err(tls_error)?;
    Ok(out)
}

/// A framed connection carrying CBOR messages.
pub type Frames<S> = Framed<S, LengthDelimitedCodec>;

/// Frames a stream for the handshake. Frames are capped at [`MAX_HANDSHAKE_FRAME`]
/// (the codec reserves a frame's whole length as soon as it reads it), until
/// [`authenticated`] lifts the cap.
pub fn frames<S: AsyncRead + AsyncWrite>(stream: S) -> Frames<S> {
    let codec = LengthDelimitedCodec::builder()
        .max_frame_length(MAX_HANDSHAKE_FRAME)
        .new_codec();
    Framed::new(stream, codec)
}

/// Allows frames up to [`MAX_FRAME`], once the peer is authenticated.
pub fn authenticated<S>(frames: &mut Frames<S>) {
    frames.codec_mut().set_max_frame_length(MAX_FRAME);
}

/// Sends one message.
pub async fn send<S, T>(frames: &mut Frames<S>, message: &T) -> Result<(), SyncError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: Serialize,
{
    let bytes = cbor(message)?;
    frames
        .send(bytes::Bytes::from(bytes))
        .await
        .map_err(SyncError::Io)
}

/// Receives one message; `Ok(None)` when the peer closed the connection.
pub async fn receive<S, T>(frames: &mut Frames<S>) -> Result<Option<T>, SyncError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: DeserializeOwned,
{
    match frames.next().await {
        Some(Ok(bytes)) => Ok(Some(from_cbor(&bytes)?)),
        Some(Err(error)) => Err(SyncError::Io(error)),
        None => Ok(None),
    }
}

/// Decodes a received frame.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, SyncError> {
    from_cbor(bytes)
}
