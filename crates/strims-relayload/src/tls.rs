// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A run's certificate authority and the relay's certificate.

use std::io;
use std::path::{Path, PathBuf};

use data_encoding::BASE64;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};

/// A run's CA and a server certificate it signed, in DER.
#[derive(Clone, Debug)]
pub struct RunCerts {
    pub ca_der: Vec<u8>,
    pub cert_der: Vec<u8>,
    /// The certificate's key, PKCS#8.
    pub key_der: Vec<u8>,
}

/// Where [`RunCerts::write`] put them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertPaths {
    /// The CA's certificate, which viewers trust.
    pub ca: PathBuf,
    /// The server's certificate, then the CA's: strims-svc's `cert=`.
    pub cert: PathBuf,
    /// The server's key: strims-svc's `key=`.
    pub key: PathBuf,
}

impl RunCerts {
    /// A new CA, and a server certificate it signs for `names`: IP
    /// addresses or DNS names.
    pub fn new(names: &[String]) -> Result<RunCerts, rcgen::Error> {
        let ca_key = KeyPair::generate()?;
        let mut ca = CertificateParams::new(Vec::<String>::new())?;
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        ca.distinguished_name
            .push(DnType::CommonName, "strims-relayload run CA");
        let ca_cert = ca.self_signed(&ca_key)?;
        let issuer = Issuer::new(ca, ca_key);
        let key = KeyPair::generate()?;
        let mut leaf = CertificateParams::new(names.to_vec())?;
        leaf.distinguished_name.push(
            DnType::CommonName,
            names.first().map_or("relay", String::as_str),
        );
        let cert = leaf.signed_by(&key, &issuer)?;
        Ok(RunCerts {
            ca_der: ca_cert.der().to_vec(),
            cert_der: cert.der().to_vec(),
            key_der: key.serialize_der(),
        })
    }

    /// Writes them in `dir` as PEM: `ca.crt`, `tls.crt` and `tls.key`.
    pub fn write(&self, dir: &Path) -> io::Result<CertPaths> {
        std::fs::create_dir_all(dir)?;
        let paths = CertPaths {
            ca: dir.join("ca.crt"),
            cert: dir.join("tls.crt"),
            key: dir.join("tls.key"),
        };
        std::fs::write(&paths.ca, pem("CERTIFICATE", &self.ca_der))?;
        std::fs::write(
            &paths.cert,
            pem("CERTIFICATE", &self.cert_der) + &pem("CERTIFICATE", &self.ca_der),
        )?;
        std::fs::write(&paths.key, pem("PRIVATE KEY", &self.key_der))?;
        std::fs::set_permissions(
            &paths.key,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )?;
        Ok(paths)
    }
}

/// `der` as a PEM block labelled `label`.
pub fn pem(label: &str, der: &[u8]) -> String {
    let b64 = BASE64.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use rustls::client::WebPkiServerVerifier;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

    use super::*;

    fn verifies(ca: &RunCerts, cert: &RunCerts, name: &str) -> bool {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(ca.ca_der.clone())).unwrap();
        let v = WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        .unwrap();
        v.verify_server_cert(
            &CertificateDer::from(cert.cert_der.clone()),
            &[],
            &ServerName::try_from(name.to_owned()).unwrap(),
            &[],
            UnixTime::now(),
        )
        .is_ok()
    }

    #[test]
    fn the_certificate_chains_to_its_run_ca_for_its_names() {
        let names = vec!["10.1.2.3".to_owned(), "relay.test".to_owned()];
        let a = RunCerts::new(&names).unwrap();
        assert!(verifies(&a, &a, "10.1.2.3"));
        assert!(verifies(&a, &a, "relay.test"));
        assert!(!verifies(&a, &a, "10.1.2.4"));
        let b = RunCerts::new(&names).unwrap();
        assert!(!verifies(&b, &a, "10.1.2.3"), "another run's CA");
    }

    #[test]
    fn written_files_are_pem() {
        let dir = std::env::temp_dir().join(format!("relayload-tls-{}", std::process::id()));
        let paths = RunCerts::new(&["127.0.0.1".to_owned()])
            .unwrap()
            .write(&dir)
            .unwrap();
        let cert = std::fs::read_to_string(&paths.cert).unwrap();
        assert_eq!(cert.matches("-----BEGIN CERTIFICATE-----").count(), 2);
        assert!(
            std::fs::read_to_string(&paths.key)
                .unwrap()
                .starts_with("-----BEGIN PRIVATE KEY-----\n")
        );
        assert!(
            std::fs::read_to_string(&paths.ca)
                .unwrap()
                .lines()
                .all(|l| l.len() <= 64)
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
