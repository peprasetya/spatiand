//! An https request by ureq as the programs make one, answered by a server whose certificate is
//! its own: TLS by the shared BoringSSL at both ends.
#![cfg(all(feature = "https", feature = "cert"))]

use std::io::{Read, Write};
use std::sync::Arc;

fn answer_once(certificate: rustls::pki_types::CertificateDer<'static>, key: Vec<u8>, versions: &[&'static rustls::SupportedProtocolVersion]) -> (u16, std::thread::JoinHandle<String>) {
    let config = rustls::ServerConfig::builder_with_provider(spatiand_tls::provider())
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], rustls::pki_types::PrivateKeyDer::Pkcs8(key.into()))
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(Arc::new(config)).unwrap(), socket);
        let mut asked = Vec::new();
        let mut some = [0u8; 4096];
        while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
            match tls.read(&mut some) {
                Ok(n) if n > 0 => asked.extend_from_slice(&some[..n]),
                // The client did not take the certificate.
                _ => return String::new(),
            }
        }
        let group = tls.conn.negotiated_key_exchange_group().unwrap().name();
        let suite = format!("{:?} {:?} {group:?}", tls.conn.protocol_version().unwrap(), tls.conn.negotiated_cipher_suite().unwrap().suite());
        tls.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{suite}", suite.len()).as_bytes()).unwrap();
        tls.conn.send_close_notify();
        let _ = tls.flush();
        suite
    });
    (port, served)
}

#[test]
fn an_https_address_is_read() {
    // What two of these agree on, as on aws-lc: with post-quantum keys where the version has them.
    for (version, first) in [
        (&rustls::version::TLS13, "TLSv1_3 TLS13_AES_256_GCM_SHA384 X25519MLKEM768"),
        (&rustls::version::TLS12, "TLSv1_2 TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384 secp384r1"),
    ] {
        let (certificate, key) = spatiand_tls::cert::new_self_signed("localhost").unwrap();
        let (port, served) = answer_once(certificate.clone(), key, &[version]);
        let trusted = ureq::tls::Certificate::from_der(certificate.as_ref()).to_owned();
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(spatiand_tls::provider())
            .root_certs(ureq::tls::RootCerts::new_with_certs(&[trusted]))
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder().tls_config(tls).proxy(None).build().into();
        let said = agent.get(format!("https://localhost:{port}/")).call().unwrap().body_mut().read_to_string().unwrap();
        assert_eq!(said, first);
        assert_eq!(served.join().unwrap(), first);
    }
}

/// As the programs ask, with the web's own roots: a certificate of nobody's is not taken.
#[test]
fn a_server_nobody_vouches_for_is_refused() {
    let (certificate, key) = spatiand_tls::cert::new_self_signed("localhost").unwrap();
    let (port, served) = answer_once(certificate, key, rustls::ALL_VERSIONS);
    let agent: ureq::Agent = ureq::Agent::config_builder().tls_config(spatiand_tls::https()).proxy(None).build().into();
    let error = agent.get(format!("https://localhost:{port}/")).call().unwrap_err().to_string();
    assert!(error.contains("UnknownIssuer"), "{error}");
    served.join().unwrap();
}
