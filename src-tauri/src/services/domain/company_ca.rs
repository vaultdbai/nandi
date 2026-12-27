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
/// else. `Err` says why, in words for the person.
///
/// - A `PRIVATE KEY` anywhere (any kind: RSA, EC, encrypted) is refused: it
///   would be copied into every container.
/// - Any other block type is refused.
/// - Text between blocks (the `openssl -text` dump, comments) is allowed.
pub fn check_pem(bytes: &[u8]) -> Result<usize, String> {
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
    let mut certificates = 0;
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
            certificates += 1;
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
    if certificates == 0 {
        return Err("It holds no certificate (no BEGIN CERTIFICATE block).".to_string());
    }
    Ok(certificates)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERT: &str =
        "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ0Zk\n-----END CERTIFICATE-----\n";

    #[test]
    fn certificates_pass_and_are_counted() {
        assert_eq!(check_pem(CERT.as_bytes()), Ok(1));
        let two = format!("# the company root\n{CERT}\nissued to: x\n{CERT}");
        assert_eq!(check_pem(two.as_bytes()), Ok(2));
        let crlf = CERT.replace('\n', "\r\n");
        assert_eq!(check_pem(crlf.as_bytes()), Ok(1));
    }

    #[test]
    fn a_private_key_is_refused_anywhere_in_the_file() {
        for label in [
            "PRIVATE KEY",
            "RSA PRIVATE KEY",
            "EC PRIVATE KEY",
            "ENCRYPTED PRIVATE KEY",
        ] {
            let key = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n");
            for file in [format!("{CERT}{key}"), format!("{key}{CERT}"), key] {
                let problem = check_pem(file.as_bytes()).unwrap_err();
                assert!(problem.contains("private key"), "{label}: {problem}");
            }
        }
        // Even named in a comment: nothing that could hold one goes in
        let comment = format!("# no PRIVATE KEY here\n{CERT}");
        assert!(check_pem(comment.as_bytes()).is_err());
    }

    #[test]
    fn other_block_types_and_odd_files_are_refused() {
        for label in [
            "PUBLIC KEY",
            "CERTIFICATE REQUEST",
            "TRUSTED CERTIFICATE",
            "X509 CRL",
        ] {
            let block = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----\n");
            let problem = check_pem(format!("{CERT}{block}").as_bytes()).unwrap_err();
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
        let nested = format!("-----BEGIN CERTIFICATE-----\n{CERT}");
        assert!(check_pem(nested.as_bytes()).is_err());
        let bad64 = "-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n";
        assert!(check_pem(bad64.as_bytes()).unwrap_err().contains("base64"));
        let header = "-----BEGIN CERTIFICATE-----\nProc-Type: 4,ENCRYPTED\nAAAA\n-----END CERTIFICATE-----\n";
        assert!(check_pem(header.as_bytes()).is_err());
    }

    #[test]
    fn a_big_file_is_refused() {
        let big = format!("{CERT}{}", "#".repeat(MAX_BYTES));
        assert!(check_pem(big.as_bytes()).unwrap_err().contains("KB"));
        let edge = vec![b'#'; MAX_BYTES];
        assert!(check_pem(&edge).unwrap_err().contains("no certificate"));
    }
}
