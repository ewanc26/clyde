//! Extra trust for private sandboxes. Production uses the public web PKI roots
//! only; `COLIBRI_BOT_CA_FILE` adds one PEM certificate on top, for the HTTP
//! client and the events socket alike.

use anyhow::{Context, Result};
use rustls_pki_types::{pem::PemObject, CertificateDer};
use std::sync::Arc;

/// Reads the PEM certificates in `path`, to add to a root store.
fn extra_roots(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let pem = std::fs::read(path)
        .with_context(|| format!("could not read COLIBRI_BOT_CA_FILE {path}"))?;
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&pem)
        .collect::<Result<_, _>>()
        .with_context(|| format!("{path} is not a PEM certificate file"))?;
    if certs.is_empty() {
        anyhow::bail!("{path} contains no certificates");
    }
    Ok(certs)
}

/// The rustls client config for the WebSocket: public roots plus any extra CA.
// ring is the provider the WebSocket crate already uses; the deprecation note is about post-quantum key exchange, which the AppView does not need for this sandbox.
#[allow(deprecated)]
pub fn client_config(ca_file: Option<&str>) -> Result<Arc<rustls::ClientConfig>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = ca_file {
        for cert in extra_roots(path)? {
            roots.add(cert)?;
        }
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Adds the extra CA, if any, to an HTTP client builder.
pub fn http_builder(
    builder: reqwest::ClientBuilder,
    ca_file: Option<&str>,
) -> Result<reqwest::ClientBuilder> {
    let Some(path) = ca_file else {
        return Ok(builder);
    };
    let mut builder = builder;
    for cert in extra_roots(path)? {
        builder = builder.add_root_certificate(reqwest::Certificate::from_der(cert.as_ref())?);
    }
    Ok(builder)
}
