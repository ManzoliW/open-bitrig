//! TLS between rig nodes: a self-signed identity per machine, pinned by
//! fingerprint. No certificate authorities or host names are involved.
//! See docs/decisions/004-pairing-and-sync.md.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme,
};

use crate::auth::write_private_bytes;

/// Folder for the certificate and key, inside rig's home folder.
pub const TLS_DIR: &str = "tls";
const CERT_FILE: &str = "cert.der";
const KEY_FILE: &str = "key.der";

/// Name sent as SNI. The pinned verifier ignores it.
pub const SERVER_NAME: &str = "rig-node";

#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("cannot read or write {path}")]
    Io { path: PathBuf, source: io::Error },
    #[error("cannot make a certificate: {0}")]
    Generate(String),
    #[error("invalid TLS setup: {0}")]
    Config(String),
}

/// This machine's certificate, key and fingerprint.
#[derive(Clone)]
pub struct Identity {
    pub cert: CertificateDer<'static>,
    key: Vec<u8>,
    pub fingerprint: String,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// The fingerprint peers pin: BLAKE3 of the certificate's DER bytes, hex.
pub fn fingerprint(cert: &[u8]) -> String {
    blake3::hash(cert).to_hex().to_string()
}

impl Identity {
    /// Loads the identity from `<home>/tls`, making one the first time.
    pub fn load_or_create(home: &Path) -> Result<Self, TlsError> {
        let dir = home.join(TLS_DIR);
        let (cert_path, key_path) = (dir.join(CERT_FILE), dir.join(KEY_FILE));
        let io_err = |path: &Path| {
            let path = path.to_owned();
            move |source| TlsError::Io { path, source }
        };
        if cert_path.is_file() && key_path.is_file() {
            let cert = fs::read(&cert_path).map_err(io_err(&cert_path))?;
            let key = fs::read(&key_path).map_err(io_err(&key_path))?;
            return Ok(Self::from_parts(cert, key));
        }
        let generated = rcgen::generate_simple_self_signed(vec![SERVER_NAME.to_owned()])
            .map_err(|e| TlsError::Generate(e.to_string()))?;
        let cert = generated.cert.der().to_vec();
        let key = generated.signing_key.serialize_der();
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        write_private_bytes(&key_path, &key).map_err(|e| TlsError::Config(e.to_string()))?;
        fs::write(&cert_path, &cert).map_err(io_err(&cert_path))?;
        let identity = Self::from_parts(cert, key);
        tracing::info!(
            fingerprint = identity.fingerprint,
            "created this node's TLS identity"
        );
        Ok(identity)
    }

    fn from_parts(cert: Vec<u8>, key: Vec<u8>) -> Self {
        Self {
            fingerprint: fingerprint(&cert),
            cert: CertificateDer::from(cert),
            key,
        }
    }

    /// Server side of the node listener.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, TlsError> {
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()));
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| TlsError::Config(e.to_string()))?
            .with_no_client_auth()
            .with_single_cert(vec![self.cert.clone()], key)
            .map_err(|e| TlsError::Config(e.to_string()))?;
        Ok(Arc::new(config))
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// What a client accepts from the server's certificate.
#[derive(Debug)]
pub enum Pin {
    /// Exactly this fingerprint (a paired node).
    Exact(String),
    /// Any certificate whose fingerprint starts with this hex prefix (the
    /// half of a pairing code). The full fingerprint seen is recorded.
    Prefix {
        prefix: String,
        seen: Mutex<Option<String>>,
    },
}

impl Pin {
    pub fn prefix(prefix: &str) -> Arc<Self> {
        Arc::new(Pin::Prefix {
            prefix: prefix.to_ascii_lowercase(),
            seen: Mutex::new(None),
        })
    }

    /// The fingerprint the server presented, once it passed.
    pub fn seen(&self) -> Option<String> {
        match self {
            Pin::Exact(fp) => Some(fp.clone()),
            Pin::Prefix { seen, .. } => seen.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        }
    }
}

/// Client config that trusts only the server certificate `pin` allows.
pub fn client_config(pin: Arc<Pin>) -> Result<Arc<ClientConfig>, TlsError> {
    let provider = provider();
    let verifier = PinnedVerifier {
        pin,
        algorithms: provider.signature_verification_algorithms,
    };
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsError::Config(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

pub fn server_name() -> ServerName<'static> {
    ServerName::try_from(SERVER_NAME).expect("a valid DNS name")
}

#[derive(Debug)]
struct PinnedVerifier {
    pin: Arc<Pin>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let presented = fingerprint(end_entity);
        let ok = match self.pin.as_ref() {
            Pin::Exact(expected) => constant_time_eq(presented.as_bytes(), expected.as_bytes()),
            Pin::Prefix { prefix, seen } => {
                let ok = presented.starts_with(prefix.as_str());
                if ok {
                    *seen.lock().unwrap_or_else(|p| p.into_inner()) = Some(presented.clone());
                }
                ok
            }
        };
        if ok {
            Ok(ServerCertVerified::assertion())
        } else {
            tracing::warn!(
                presented,
                "refused a node certificate with the wrong fingerprint"
            );
            Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    // The handshake signatures are still checked: they prove the server
    // holds the key of the certificate we pinned.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Compares two byte strings in time that depends only on their lengths.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_created_once_and_reloaded() {
        let home = tempfile::tempdir().unwrap();
        let first = Identity::load_or_create(home.path()).unwrap();
        let again = Identity::load_or_create(home.path()).unwrap();
        assert_eq!(first.fingerprint, again.fingerprint);
        assert_eq!(first.fingerprint.len(), 64);
        first.server_config().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(home.path().join(TLS_DIR).join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn constant_time_compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
