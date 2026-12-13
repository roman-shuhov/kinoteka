//! The server's own TLS, for connections from outside the home network, on the same port as plain HTTP.
//!
//! The certificate is made once, the first time the server starts, and kept in the data folder. Nobody but the
//! server signs it: an app learns its fingerprint while pairing at home and trusts exactly that certificate
//! afterwards, so no certificate authority, and nothing on the internet, is involved. A connection that opens with a
//! TLS handshake gets TLS; any other is plain HTTP, as before.

use crate::api::Transport;
use crate::util::sha256_hex;
use anyhow::{Context, Result};
use axum::extract::ConnectInfo;
use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tower::Service;

/// The first byte of every TLS connection: a handshake record.
const HANDSHAKE: u8 = 0x16;

pub struct Tls {
    acceptor: TlsAcceptor,
    /// SHA-256 of the certificate, lowercase hex: what apps pin.
    pub fingerprint: String,
}

impl Tls {
    /// The certificate in the data folder, made the first time.
    pub fn load_or_create(data_dir: &Path) -> Result<Tls> {
        let dir = data_dir.join("tls");
        let (cert_path, key_path) = (dir.join("cert.der"), dir.join("key.der"));
        let (cert, key) = match (std::fs::read(&cert_path), std::fs::read(&key_path)) {
            (Ok(cert), Ok(key)) if !cert.is_empty() && !key.is_empty() => (cert, key),
            _ => {
                let (cert, key) = make()?;
                std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
                write_private(&key_path, &key)?;
                std::fs::write(&cert_path, &cert).with_context(|| format!("writing {}", cert_path.display()))?;
                tracing::info!("made the server's certificate for connections from outside, in {}", dir.display());
                (cert, key)
            }
        };
        let fingerprint = sha256_hex(&cert);
        #[allow(deprecated)] // the ring provider, as for the televisions (see cast::link)
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
            .context("the server's certificate in the data folder cannot be used; remove the tls folder to make a new one")?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Tls { acceptor: TlsAcceptor::from(Arc::new(config)), fingerprint })
    }
}

/// A self-signed certificate (ECDSA P-256) and its key (PKCS#8), both DER.
fn make() -> Result<(Vec<u8>, Vec<u8>)> {
    let key = rcgen::KeyPair::generate()?;
    let mut params = rcgen::CertificateParams::new(vec!["kinoteka.local".to_string()])?;
    params.distinguished_name.push(rcgen::DnType::CommonName, "Kinoteka");
    let cert = params.self_signed(&key)?;
    Ok((cert.der().to_vec(), key.serialize_der()))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| format!("writing {}", path.display()))?;
    file.write_all(bytes)?;
    Ok(())
}

/// Accepts connections until `stop` resolves: TLS for those that open with a handshake, plain HTTP for the rest.
pub async fn serve(listener: TcpListener, router: Router, tls: Arc<Tls>, stop: impl std::future::Future<Output = ()>) {
    tokio::pin!(stop);
    loop {
        let (stream, peer) = tokio::select! {
            _ = &mut stop => return,
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(e) => {
                    // Out of file descriptors and the like: wait a moment rather than spin.
                    tracing::warn!("could not accept a connection: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let (router, tls) = (router.clone(), tls.clone());
        tokio::spawn(async move {
            let _ = stream.set_nodelay(true);
            let mut first = [0u8; 1];
            match tokio::time::timeout(Duration::from_secs(30), stream.peek(&mut first)).await {
                Ok(Ok(1)) if first[0] == HANDSHAKE => {
                    match tokio::time::timeout(Duration::from_secs(15), tls.acceptor.accept(stream)).await {
                        Ok(Ok(stream)) => connection(stream, peer, true, router).await,
                        Ok(Err(e)) => tracing::debug!("TLS handshake with {peer} failed: {e}"),
                        Err(_) => tracing::debug!("TLS handshake with {peer} took too long"),
                    }
                }
                Ok(Ok(_)) => connection(stream, peer, false, router).await,
                _ => {}
            }
        });
    }
}

async fn connection<S>(stream: S, peer: SocketAddr, tls: bool, router: Router)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let service = tower::service_fn(move |mut req: axum::http::Request<hyper::body::Incoming>| {
        req.extensions_mut().insert(ConnectInfo(peer));
        req.extensions_mut().insert(Transport { tls });
        router.clone().call(req)
    });
    let builder = auto::Builder::new(TokioExecutor::new());
    if let Err(e) = builder.serve_connection_with_upgrades(TokioIo::new(stream), TowerToHyperService::new(service)).await {
        tracing::trace!("connection with {peer} ended: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_certificate_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let first = Tls::load_or_create(dir.path()).unwrap();
        let again = Tls::load_or_create(dir.path()).unwrap();
        assert_eq!(first.fingerprint, again.fingerprint);
        assert_eq!(first.fingerprint.len(), 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("tls/key.der")).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "the key is the server's alone");
        }
    }
}
