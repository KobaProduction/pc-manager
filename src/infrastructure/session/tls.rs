use std::{
    fs::File,
    io::{self, BufReader, Read},
    net::{IpAddr, Ipv4Addr},
    path::Path,
    sync::Arc,
};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
const IDENTITY_LIMIT: u64 = 16_384;

pub struct TlsIdentity {
    pub config: Arc<ServerConfig>,
    pub fingerprint: String,
    pub authority_pem: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct PemPair {
    certificate: String,
    key: String,
}

pub fn home_assistant(directory: &Path) -> io::Result<TlsIdentity> {
    let path = directory.join("home-assistant-identity.json");
    let identity = load_or_create(&path, "Koba PC Manager", false)?;
    install_identity(&identity, None)
}

pub fn mcp(directory: &Path, addresses: &[Ipv4Addr]) -> io::Result<TlsIdentity> {
    if addresses.is_empty() {
        return Err(io::Error::other("no local network addresses"));
    }
    let authority = load_or_create(
        &directory.join("mcp-lan-authority.json"),
        "Koba PC Manager MCP",
        true,
    )?;
    let pair = server_certificate(&authority, addresses)?;
    install_identity(&pair, Some(authority.certificate))
}

fn server_certificate(authority: &PemPair, addresses: &[Ipv4Addr]) -> io::Result<PemPair> {
    let authority_key = KeyPair::from_pem(&authority.key).map_err(io::Error::other)?;
    let issuer = Issuer::from_ca_cert_pem(&authority.certificate, authority_key)
        .map_err(io::Error::other)?;
    let key = KeyPair::generate().map_err(io::Error::other)?;
    let mut params = parameters("Koba PC Manager MCP Server", false);
    params.subject_alt_names = addresses
        .iter()
        .copied()
        .chain([Ipv4Addr::LOCALHOST])
        .map(|address| SanType::IpAddress(IpAddr::V4(address)))
        .collect();
    let leaf = params.signed_by(&key, &issuer).map_err(io::Error::other)?;
    Ok(PemPair {
        certificate: leaf.pem(),
        key: key.serialize_pem(),
    })
}

fn load_or_create(path: &Path, name: &str, authority: bool) -> io::Result<PemPair> {
    match load_text(path) {
        Ok(text) => return serde_json::from_str(&text).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let key = KeyPair::generate().map_err(io::Error::other)?;
    let cert = parameters(name, authority)
        .self_signed(&key)
        .map_err(io::Error::other)?;
    let identity = PemPair {
        certificate: cert.pem(),
        key: key.serialize_pem(),
    };
    let data = serde_json::to_vec(&identity).map_err(io::Error::other)?;
    crate::store::write_document(path, &data)?;
    Ok(identity)
}

fn parameters(name: &str, authority: bool) -> CertificateParams {
    let mut params = CertificateParams::default();
    let mut subject = DistinguishedName::new();
    subject.push(DnType::CommonName, name);
    params.distinguished_name = subject;
    if authority {
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    } else {
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    }
    params
}

fn install_identity(pair: &PemPair, authority_pem: Option<String>) -> io::Result<TlsIdentity> {
    let mut chain = certificates(&pair.certificate)?;
    let first = chain
        .first()
        .ok_or_else(|| io::Error::other("missing server certificate"))?;
    let fingerprint = format!("{:x}", Sha256::digest(first.as_ref()));
    if let Some(authority) = &authority_pem {
        chain.extend(certificates(authority)?);
    }
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut pair.key.as_bytes())?
        .ok_or_else(|| io::Error::other("missing server key"))?;
    let config = server_config(chain, key)?;
    Ok(TlsIdentity {
        config: Arc::new(config),
        fingerprint,
        authority_pem,
    })
}

fn certificates(pem: &str) -> io::Result<Vec<CertificateDer<'static>>> {
    rustls_pemfile::certs(&mut pem.as_bytes()).collect()
}
fn server_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> io::Result<ServerConfig> {
    let provider = rustls::crypto::ring::default_provider();
    ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(io::Error::other)
}

fn load_text(path: &Path) -> io::Result<String> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("TLS identity is not a regular file"));
    }
    let mut text = String::new();
    BufReader::new(File::open(path)?)
        .take(IDENTITY_LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > IDENTITY_LIMIT {
        return Err(io::Error::other("TLS identity exceeds size limit"));
    }
    Ok(text)
}
