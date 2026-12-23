// Licensed under the Apache License, Version 2.0

//! A rustls client configuration that accepts what Node.js `tls.connect` accepts, and the server one.
//!
//! Node.js verifies with OpenSSL, then `tls.checkServerIdentity`. webpki is stricter in three
//! cases, and this verifier falls back to the Node.js rule for them:
//! - a server certificate that is itself in `ca` (a self-signed certificate) is trusted;
//! - an X.509 v1 certificate is accepted (webpki only reads v3 leaves);
//! - a certificate with no DNS subject alternative name matches on its subject CN.

use std::sync::{Arc, OnceLock};

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, RootCertStore, SignatureScheme};

use super::tls_config::TlsOptions;

fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider())).clone()
}

/// The default client of Node.js: Mozilla's root store, verification on.
pub(crate) fn default_client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let options = TlsOptions { reject_unauthorized: Some(true), ..Default::default() };
            client_config(&options).expect("the default TLS client configuration is valid")
        })
        .clone()
}

/// `rejectUnauthorized: false` without other options.
pub(crate) fn insecure_client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let options = TlsOptions { reject_unauthorized: Some(false), ..Default::default() };
            client_config(&options).expect("the insecure TLS client configuration is valid")
        })
        .clone()
}

/// Build the client configuration for the options of a `tls-config` node.
pub(crate) fn client_config(options: &TlsOptions) -> crate::Result<Arc<rustls::ClientConfig>> {
    let provider = provider();
    let identity = match &options.pfx {
        Some(pfx) => Some(super::pkcs12::parse_pfx(pfx, options.passphrase.as_deref())?),
        None => None,
    };
    // Node.js: `ca` replaces the default roots.
    let mut pinned: Vec<CertificateDer<'static>> = match &options.ca {
        Some(ca) => CertificateDer::pem_slice_iter(ca)
            .collect::<Result<_, _>>()
            .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("Invalid CA certificate: {e}")))?,
        None => Vec::new(),
    };
    let mut roots = RootCertStore::empty();
    if options.ca.is_none() {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    // Node.js adds the other certificates of a `pfx` to the trusted CAs.
    if let Some(identity) = &identity {
        pinned.extend(identity.ca.iter().cloned());
    }
    for cert in &pinned {
        // A certificate webpki cannot use as an anchor stays pinned below.
        let _ = roots.add(cert.clone());
    }
    let webpki = if roots.is_empty() {
        None
    } else {
        Some(
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("TLS verifier: {e}")))?,
        )
    };
    let verifier = Arc::new(NodeVerifier {
        webpki,
        pinned,
        verify: options.reject_unauthorized != Some(false),
        provider: provider.clone(),
    });

    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("TLS protocol versions: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier);

    let mut config = match certified_key(identity, options, &provider)? {
        Some(certified) => builder.with_client_cert_resolver(Arc::new(OwnCert(certified))),
        None => builder.with_no_client_auth(),
    };
    if let Some(alpn) = &options.alpn_protocol {
        config.alpn_protocols = vec![alpn.as_bytes().to_vec()];
    }
    Ok(Arc::new(config))
}

/// Build the server configuration for the options of a `tls-config` node. It asks for no client certificate.
#[cfg(feature = "nodes_tcp")]
pub(crate) fn server_config(options: &TlsOptions) -> crate::Result<Arc<rustls::ServerConfig>> {
    let provider = provider();
    let identity = match &options.pfx {
        Some(pfx) => Some(super::pkcs12::parse_pfx(pfx, options.passphrase.as_deref())?),
        None => None,
    };
    let certified = certified_key(identity, options, &provider)?
        .ok_or_else(|| crate::PnexFlowError::invalid_operation("A TLS server needs a certificate and its key"))?;
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("TLS protocol versions: {e}")))?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(OwnCert(certified)));
    if let Some(alpn) = &options.alpn_protocol {
        config.alpn_protocols = vec![alpn.as_bytes().to_vec()];
    }
    Ok(Arc::new(config))
}

/// The certificate and the key of `options`: those of the `pfx` first.
fn certified_key(
    identity: Option<super::pkcs12::Identity>,
    options: &TlsOptions,
    provider: &CryptoProvider,
) -> crate::Result<Option<Arc<rustls::sign::CertifiedKey>>> {
    let (chain, key) = match (identity, &options.cert, &options.key) {
        (Some(identity), _, _) => (identity.chain, identity.key),
        (None, Some(cert), Some(key)) => {
            let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert)
                .collect::<Result<_, _>>()
                .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("Invalid certificate: {e}")))?;
            let key = if is_encrypted_pem(key) {
                super::pkcs12::decrypt_pem_key(key, options.passphrase.as_deref())?
            } else {
                PrivateKeyDer::from_pem_slice(key)
                    .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("Invalid private key: {e}")))?
            };
            (chain, key)
        }
        _ => return Ok(None),
    };
    let signing_key = provider
        .key_provider
        .load_private_key(key)
        .map_err(|e| crate::PnexFlowError::invalid_operation(&format!("Invalid private key: {e}")))?;
    // Not `with_client_auth_cert` nor `with_single_cert`: their key check parses the certificate with
    // webpki, which refuses X.509 v1. OpenSSL, and so Node.js, accepts it.
    Ok(Some(Arc::new(rustls::sign::CertifiedKey::new(chain, signing_key))))
}

#[derive(Debug)]
struct OwnCert(Arc<rustls::sign::CertifiedKey>);

#[cfg(feature = "nodes_tcp")]
impl rustls::server::ResolvesServerCert for OwnCert {
    fn resolve(&self, _hello: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }
}

impl rustls::client::ResolvesClientCert for OwnCert {
    fn resolve(&self, _hints: &[&[u8]], _schemes: &[SignatureScheme]) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }

    fn has_certs(&self) -> bool {
        true
    }
}

fn is_encrypted_pem(pem: &[u8]) -> bool {
    let text = String::from_utf8_lossy(pem);
    text.contains("ENCRYPTED PRIVATE KEY") || text.contains("Proc-Type: 4,ENCRYPTED")
}

#[derive(Debug)]
struct NodeVerifier {
    webpki: Option<Arc<WebPkiServerVerifier>>,
    pinned: Vec<CertificateDer<'static>>,
    verify: bool,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for NodeVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if !self.verify {
            return Ok(ServerCertVerified::assertion());
        }
        let err = match &self.webpki {
            Some(webpki) => match webpki.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            {
                Ok(ok) => return Ok(ok),
                Err(err) => err,
            },
            None => rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer),
        };
        let name_only = matches!(
            err,
            rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
            )
        );
        let pinned = self.pinned.iter().any(|c| c.as_ref() == end_entity.as_ref());
        if !name_only && !pinned {
            return Err(err);
        }
        let cert = der::Certificate::parse(end_entity).ok_or(err)?;
        if pinned && !cert.valid_at(now.as_secs()) {
            return Err(rustls::Error::InvalidCertificate(CertificateError::Expired));
        }
        if cert.matches_host(server_name) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(CertificateError::NotValidForName))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algs = &self.provider.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, algs)
            .or_else(|err| self.verify_with_spki(message, cert, dss, err))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algs = &self.provider.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, algs)
            .or_else(|err| self.verify_with_spki(message, cert, dss, err))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

impl NodeVerifier {
    /// The handshake signature, with the key read from the certificate here: webpki refuses to
    /// parse an X.509 v1 certificate, so `verify_tls1x_signature` cannot.
    fn verify_with_spki(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
        err: rustls::Error,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let parsed = der::Certificate::parse(cert).ok_or_else(|| err.clone())?;
        let mapping = self.provider.signature_verification_algorithms.mapping;
        let algs = mapping.iter().find(|(scheme, _)| *scheme == dss.scheme).map(|(_, algs)| *algs).unwrap_or(&[]);
        for alg in algs {
            if alg.public_key_alg_id().as_ref() == parsed.spki_alg_id {
                return alg
                    .verify_signature(parsed.spki_key, message, dss.signature())
                    .map(|_| HandshakeSignatureValid::assertion())
                    .map_err(|_| rustls::Error::InvalidCertificate(CertificateError::BadSignature));
            }
        }
        Err(err)
    }
}

/// Just enough DER to read an X.509 certificate of any version.
pub(super) mod der {
    use rustls::pki_types::ServerName;

    pub(crate) fn tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, rest) = input.split_first()?;
        let (&first, rest) = rest.split_first()?;
        let (len, rest) = if first < 0x80 {
            (first as usize, rest)
        } else {
            let n = (first & 0x7f) as usize;
            if n == 0 || n > 4 || rest.len() < n {
                return None;
            }
            (rest[..n].iter().fold(0usize, |acc, b| (acc << 8) | *b as usize), &rest[n..])
        };
        if rest.len() < len {
            return None;
        }
        Some((tag, &rest[..len], &rest[len..]))
    }

    const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
    const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];

    pub(super) struct Certificate<'a> {
        not_before: i64,
        not_after: i64,
        common_names: Vec<String>,
        dns_names: Vec<String>,
        ip_addresses: Vec<Vec<u8>>,
        /// The content of the `AlgorithmIdentifier` of the subject public key.
        pub spki_alg_id: &'a [u8],
        /// The `subjectPublicKey` bits.
        pub spki_key: &'a [u8],
    }

    impl<'a> Certificate<'a> {
        pub fn parse(der: &'a [u8]) -> Option<Self> {
            let (_, cert, _) = tlv(der)?;
            let (_, mut tbs, _) = tlv(cert)?;
            let next = |input: &mut &'a [u8]| -> Option<(u8, &'a [u8])> {
                let (tag, value, rest) = tlv(input)?;
                *input = rest;
                Some((tag, value))
            };
            let (mut tag, mut value) = next(&mut tbs)?;
            if tag == 0xa0 {
                (tag, value) = next(&mut tbs)?; // version, then the serial number
            }
            let _ = (tag, value);
            next(&mut tbs)?; // signature algorithm
            next(&mut tbs)?; // issuer
            let (_, mut validity) = next(&mut tbs)?;
            let not_before = time(next(&mut validity)?)?;
            let not_after = time(next(&mut validity)?)?;
            let (_, subject) = next(&mut tbs)?;
            let (_, spki) = next(&mut tbs)?;
            let (_, spki_alg_id, rest) = tlv(spki)?;
            let (_, bits, _) = tlv(rest)?;
            let spki_key = bits.get(1..)?;

            let mut common_names = Vec::new();
            let mut rdns = subject;
            while let Some((_, set, rest)) = tlv(rdns) {
                rdns = rest;
                let mut atvs = set;
                while let Some((_, atv, rest)) = tlv(atvs) {
                    atvs = rest;
                    let (_, oid, rest) = tlv(atv)?;
                    if oid == OID_CN {
                        let (_, value, _) = tlv(rest)?;
                        common_names.push(String::from_utf8_lossy(value).into_owned());
                    }
                }
            }

            let (mut dns_names, mut ip_addresses) = (Vec::new(), Vec::new());
            while let Some((tag, value)) = next(&mut tbs) {
                if tag != 0xa3 {
                    continue;
                }
                let (_, mut exts, _) = tlv(value)?;
                while let Some((_, ext, rest)) = tlv(exts) {
                    exts = rest;
                    let (_, oid, mut rest) = tlv(ext)?;
                    if oid != OID_SAN {
                        continue;
                    }
                    let (mut tag, mut value, mut after) = tlv(rest)?;
                    if tag == 0x01 {
                        rest = after; // critical flag
                        (tag, value, after) = tlv(rest)?;
                    }
                    let _ = (tag, after);
                    let (_, mut names, _) = tlv(value)?;
                    while let Some((tag, name, rest)) = tlv(names) {
                        names = rest;
                        match tag {
                            0x82 => dns_names.push(String::from_utf8_lossy(name).into_owned()),
                            0x87 => ip_addresses.push(name.to_vec()),
                            _ => {}
                        }
                    }
                }
            }
            Some(Certificate { not_before, not_after, common_names, dns_names, ip_addresses, spki_alg_id, spki_key })
        }

        pub fn valid_at(&self, now: u64) -> bool {
            let now = now as i64;
            self.not_before <= now && now <= self.not_after
        }

        /// Node.js `tls.checkServerIdentity`.
        pub fn matches_host(&self, name: &ServerName<'_>) -> bool {
            match name {
                ServerName::IpAddress(ip) => {
                    let octets: Vec<u8> = match std::net::IpAddr::from(*ip) {
                        std::net::IpAddr::V4(v4) => v4.octets().to_vec(),
                        std::net::IpAddr::V6(v6) => v6.octets().to_vec(),
                    };
                    self.ip_addresses.contains(&octets)
                }
                ServerName::DnsName(dns) => {
                    let host = split_host(dns.as_ref());
                    let patterns = if self.dns_names.is_empty() { &self.common_names } else { &self.dns_names };
                    patterns.iter().any(|pattern| check(&host, pattern))
                }
                _ => false,
            }
        }
    }

    fn split_host(host: &str) -> Vec<String> {
        host.to_ascii_lowercase().trim_end_matches('.').split('.').map(str::to_owned).collect()
    }

    /// `check(hostParts, pattern, wildcards = true)` of Node.js `lib/tls.js`.
    fn check(host: &[String], pattern: &str) -> bool {
        let parts = split_host(pattern);
        if pattern.is_empty() || host.len() != parts.len() || parts.iter().any(String::is_empty) {
            return false;
        }
        if parts.iter().any(|p| p.chars().any(|c| !('\u{21}'..='\u{7f}').contains(&c))) {
            return false;
        }
        if (1..host.len()).any(|i| host[i] != parts[i]) {
            return false;
        }
        let (host_sub, pattern_sub) = (&host[0], &parts[0]);
        let pieces: Vec<&str> = pattern_sub.splitn(3, '*').collect();
        if pieces.len() == 1 || pattern_sub.contains("xn--") {
            return host_sub == pattern_sub;
        }
        if pieces.len() > 2 || parts.len() <= 2 {
            return false;
        }
        let (prefix, suffix) = (pieces[0], pieces[1]);
        prefix.len() + suffix.len() <= host_sub.len() && host_sub.starts_with(prefix) && host_sub.ends_with(suffix)
    }

    /// `UTCTime` or `GeneralizedTime`, in seconds since the Unix epoch.
    fn time((tag, value): (u8, &[u8])) -> Option<i64> {
        let text = std::str::from_utf8(value).ok()?;
        let digits = |s: &str| s.parse::<i64>().ok();
        let (year, rest) = match tag {
            0x17 => {
                let yy = digits(text.get(0..2)?)?;
                (if yy < 50 { 2000 + yy } else { 1900 + yy }, text.get(2..)?)
            }
            0x18 => (digits(text.get(0..4)?)?, text.get(4..)?),
            _ => return None,
        };
        let field = |i: usize| digits(rest.get(i..i + 2)?);
        let (month, day, hour, minute) = (field(0)?, field(2)?, field(4)?, field(6)?);
        let second = field(8).unwrap_or(0);
        // Days from the civil date (Howard Hinnant's algorithm).
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146097 + doe - 719468;
        Some(days * 86400 + hour * 3600 + minute * 60 + second)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn wildcard_rules_are_the_node_ones() {
            let host = split_host("a.example.com");
            assert!(check(&host, "*.example.com"));
            assert!(check(&host, "A.Example.com"));
            assert!(!check(&host, "*.com"));
            assert!(!check(&split_host("example.com"), "*.com"));
            assert!(!check(&host, "b.example.com"));
        }

        #[test]
        fn times_are_unix_seconds() {
            assert_eq!(time((0x17, b"700101000000Z")), Some(0));
            assert_eq!(time((0x18, b"21180220064855Z")), Some(4674782935));
        }
    }
}
