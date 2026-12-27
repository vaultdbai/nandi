//! The company CA a package registry's certificate is signed by (npm
//! `cafile`, pip `cert`, uv's `SSL_CERT_FILE`, or Settings). It goes into
//! containers read-only, so the file is checked first: certificates only.
//! Pure: the caller reads the file.

use base64::Engine as _;

/// A CA bundle holds a few certificates; a megabyte is far more than any
/// company's, and a bigger file is something else
pub const MAX_BYTES: usize = 1024 * 1024;

const BEGIN: &str = "-----BEGIN ";
const END: &str = "-----END ";
const DASHES: &str = "-----";

/// Checks that `bytes` is a PEM file of `CERTIFICATE` blocks and nothing
/// else, and returns those certificates as a new PEM file: only what was
/// checked, so text between the blocks never travels on. `Err` says why, in
/// words for the person.
///
/// - A `PRIVATE KEY` anywhere (any kind: RSA, EC, encrypted) is refused: it
///   would be copied into every container.
/// - Any other block type is refused, and so is a block whose bytes aren't
///   an X.509 certificate (a key labelled `CERTIFICATE`).
/// - Text between blocks (the `openssl -text` dump, comments) is allowed
///   and left out.
pub fn check_pem(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "It is {} KB. A CA file is a few certificates, under {} KB.",
            bytes.len() / 1024,
            MAX_BYTES / 1024
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "It isn't a PEM text file (a DER certificate won't do).".to_string())?;
    if text.to_ascii_uppercase().contains("PRIVATE KEY") {
        return Err("It holds a private key. Nandi copies this file into containers, so it must hold certificates only.".to_string());
    }
    let mut certificates: Vec<Vec<u8>> = Vec::new();
    let mut open: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if let Some(label) = line
            .strip_prefix(BEGIN)
            .and_then(|rest| rest.strip_suffix(DASHES))
        {
            if open.is_some() {
                return Err("A certificate block starts inside another.".to_string());
            }
            if label != "CERTIFICATE" {
                return Err(format!(
                    "It holds a {label} block. Only CERTIFICATE blocks are allowed."
                ));
            }
            open = Some(String::new());
        } else if let Some(label) = line
            .strip_prefix(END)
            .and_then(|rest| rest.strip_suffix(DASHES))
        {
            let Some(body) = open.take().filter(|_| label == "CERTIFICATE") else {
                return Err("A certificate block ends without a start.".to_string());
            };
            let der = base64::engine::general_purpose::STANDARD
                .decode(body.as_bytes())
                .map_err(|_| "A certificate block isn't valid base64.".to_string())?;
            if der.is_empty() {
                return Err("A certificate block is empty.".to_string());
            }
            if !is_certificate(&der) {
                return Err(format!(
                    "Certificate {} isn't an X.509 certificate.",
                    certificates.len() + 1
                ));
            }
            certificates.push(der);
        } else if let Some(body) = open.as_mut() {
            // PEM headers (`Proc-Type: ...`) belong to encrypted keys
            if line.contains(':') {
                return Err("A certificate block has a header line.".to_string());
            }
            body.push_str(line);
        }
    }
    if open.is_some() {
        return Err("The last certificate block has no end line.".to_string());
    }
    if certificates.is_empty() {
        return Err("It holds no certificate (no BEGIN CERTIFICATE block).".to_string());
    }
    Ok(to_pem(&certificates))
}

/// Whether `der` parses as an X.509 certificate a TLS client can trust (the
/// same parse rustls does for its roots). A private key never does.
fn is_certificate(der: &[u8]) -> bool {
    let der = rustls_pki_types::CertificateDer::from(der.to_vec());
    rustls::RootCertStore::empty().add(der).is_ok()
}

/// `certificates` as PEM: one `CERTIFICATE` block each, 64 columns
fn to_pem(certificates: &[Vec<u8>]) -> Vec<u8> {
    let mut pem = String::new();
    for der in certificates {
        let body = base64::engine::general_purpose::STANDARD.encode(der);
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        for line in body.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).unwrap_or_default());
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
    }
    pem.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real CA certificate, made fresh
    fn certificate() -> String {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["ca.example.com".to_string()]).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.self_signed(&key).unwrap().pem()
    }

    fn count(pem: &[u8]) -> usize {
        String::from_utf8_lossy(pem)
            .matches("-----BEGIN CERTIFICATE-----")
            .count()
    }

    #[test]
    fn certificates_pass_and_only_they_go_on() {
        let cert = certificate();
        assert_eq!(count(&check_pem(cert.as_bytes()).unwrap()), 1);
        let two = format!(
            "# the company root\n{cert}\nissued to: x\n{}",
            certificate()
        );
        let clean = check_pem(two.as_bytes()).unwrap();
        assert_eq!(count(&clean), 2);
        // The text between the blocks is left out, and what goes on passes
        let text = String::from_utf8(clean.clone()).unwrap();
        assert!(!text.contains("company root") && !text.contains("issued"));
        assert_eq!(check_pem(&clean).unwrap(), clean);
        let crlf = cert.replace('\n', "\r\n");
        assert_eq!(
            check_pem(crlf.as_bytes()).unwrap(),
            check_pem(cert.as_bytes()).unwrap()
        );
    }

    #[test]
    fn a_key_outside_the_blocks_never_goes_on() {
        let key = rcgen::KeyPair::generate().unwrap().serialize_der();
        let bare = base64::engine::general_purpose::STANDARD.encode(key);
        let file = format!("{bare}\n{}", certificate());
        let clean = String::from_utf8(check_pem(file.as_bytes()).unwrap()).unwrap();
        assert!(!clean.contains(&bare[..40]), "{clean}");
    }

    #[test]
    fn a_key_labelled_certificate_is_refused() {
        let key = rcgen::KeyPair::generate().unwrap().serialize_der();
        let body = base64::engine::general_purpose::STANDARD.encode(key);
        let file = format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n");
        let problem = check_pem(file.as_bytes()).unwrap_err();
        assert!(problem.contains("isn't an X.509 certificate"), "{problem}");
        let junk = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        assert!(check_pem(junk.as_bytes()).is_err());
    }

    #[test]
    fn a_private_key_is_refused_anywhere_in_the_file() {
        let cert = certificate();
        for label in [
            "PRIVATE KEY",
            "RSA PRIVATE KEY",
            "EC PRIVATE KEY",
            "ENCRYPTED PRIVATE KEY",
        ] {
            let key = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n");
            for file in [format!("{cert}{key}"), format!("{key}{cert}"), key] {
                let problem = check_pem(file.as_bytes()).unwrap_err();
                assert!(problem.contains("private key"), "{label}: {problem}");
            }
        }
        // Even named in a comment: nothing that could hold one goes in
        let comment = format!("# no private key here\n{cert}");
        assert!(check_pem(comment.as_bytes()).is_err());
    }

    #[test]
    fn other_block_types_and_odd_files_are_refused() {
        let cert = certificate();
        for label in [
            "PUBLIC KEY",
            "CERTIFICATE REQUEST",
            "TRUSTED CERTIFICATE",
            "X509 CRL",
        ] {
            let block = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n");
            let problem = check_pem(format!("{cert}{block}").as_bytes()).unwrap_err();
            assert!(problem.contains(label), "{problem}");
        }
        assert!(check_pem(b"").unwrap_err().contains("no certificate"));
        assert!(check_pem(b"just text")
            .unwrap_err()
            .contains("no certificate"));
        assert!(check_pem(&[0xff, 0xfe, 0x00]).unwrap_err().contains("PEM"));
        let unended = "-----BEGIN CERTIFICATE-----\nAAAA\n";
        assert!(check_pem(unended.as_bytes())
            .unwrap_err()
            .contains("no end"));
        let nested = format!("-----BEGIN CERTIFICATE-----\n{cert}");
        assert!(check_pem(nested.as_bytes()).is_err());
        let bad64 = "-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n";
        assert!(check_pem(bad64.as_bytes()).unwrap_err().contains("base64"));
        let header = "-----BEGIN CERTIFICATE-----\nProc-Type: 4,ENCRYPTED\nAAAA\n-----END CERTIFICATE-----\n";
        assert!(check_pem(header.as_bytes()).is_err());
    }

    #[test]
    fn a_big_file_is_refused() {
        let big = format!("{}{}", certificate(), "#".repeat(MAX_BYTES));
        assert!(check_pem(big.as_bytes()).unwrap_err().contains("KB"));
        let edge = vec![b'#'; MAX_BYTES];
        assert!(check_pem(&edge).unwrap_err().contains("no certificate"));
    }
}
