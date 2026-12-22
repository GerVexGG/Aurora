use super::{Output, error, invalid};
use crate::aurora_core::contracts::{Category, Error};
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_cert_signed_by_trust_anchor, verify_server_name,
    },
    crypto::{WebPkiSupportedAlgorithms, ring},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::ParsedCertificate,
};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpStream, lookup_host};
use tokio_rustls::TlsConnector;
use url::Url;
use x509_parser::prelude::*;

struct Target {
    host: String,
    port: u16,
}

fn target(input: &str) -> Result<Target, Error> {
    let input = input.trim();
    if input.len() > 4096 || input.chars().any(char::is_control) || input.contains('\\') {
        return Err(invalid("Укажите домен или HTTPS-адрес."));
    }
    let url = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let url = Url::parse(&url).map_err(|_| invalid("Некорректный HTTPS-адрес."))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("Допустим только HTTPS-адрес без логина и пароля."));
    }
    let host = url
        .host_str()
        .ok_or_else(|| invalid("Не указано имя сервера."))?
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_owned();
    let port = url
        .port_or_known_default()
        .filter(|port| *port != 0)
        .ok_or_else(|| invalid("Некорректный HTTPS-порт."))?;
    Ok(Target { host, port })
}

type Roots = Result<Arc<RootCertStore>, Error>;

fn roots(load: impl FnOnce() -> rustls_native_certs::CertificateResult) -> Roots {
    let store = load();
    let mut roots = RootCertStore::empty();
    let (_, rejected) = roots.add_parsable_certificates(store.certs);
    if roots.is_empty() || !store.errors.is_empty() || rejected != 0 {
        return Err(error(
            "tls_trust_store",
            Category::DependencyUnavailable,
            "Не удалось полностью прочитать доверенные корни Windows.",
        ));
    }
    Ok(Arc::new(roots))
}

#[derive(Debug)]
struct Capture {
    verifier: Arc<WebPkiServerVerifier>,
    roots: Arc<RootCertStore>,
    algorithms: WebPkiSupportedAlgorithms,
    report: Mutex<Option<Peer>>,
}
#[derive(Debug)]
struct Peer {
    chain: Vec<CertificateDer<'static>>,
    name: Result<(), rustls::Error>,
    trust: Result<(), rustls::Error>,
    has_ocsp: bool,
}

impl ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if chain.len() > 15
            || leaf.len() + chain.iter().map(|cert| cert.len()).sum::<usize>() > 512 * 1024
        {
            return Err(rustls::Error::General(
                "Certificate chain exceeds the inspection limit".into(),
            ));
        }
        let cert = ParsedCertificate::try_from(leaf)?;
        let trust = verify_server_cert_signed_by_trust_anchor(
            &cert,
            &self.roots,
            chain,
            now,
            self.algorithms.all,
        );
        let hostname = verify_server_name(&cert, name);
        let peer = Peer {
            chain: std::iter::once(leaf)
                .chain(chain.iter())
                .map(|cert| cert.clone().into_owned())
                .collect(),
            name: hostname,
            trust,
            has_ocsp: !ocsp.is_empty(),
        };
        if let Ok(mut report) = self.report.lock() {
            *report = Some(peer);
        }
        // This verifier never accepts a certificate rejected by the standard verifier.
        self.verifier
            .verify_server_cert(leaf, chain, name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier
            .verify_tls12_signature(message, cert, signature)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier
            .verify_tls13_signature(message, cert, signature)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
}

fn short(value: impl ToString) -> String {
    value.to_string().chars().take(1024).collect()
}

fn trust_error(error: &rustls::Error) -> &'static str {
    use rustls::CertificateError::*;
    match error {
        rustls::Error::InvalidCertificate(Expired | ExpiredContext { .. }) => {
            "Срок действия сертификата в цепочке истёк"
        }
        rustls::Error::InvalidCertificate(NotValidYet | NotValidYetContext { .. }) => {
            "Срок действия сертификата в цепочке ещё не начался"
        }
        rustls::Error::InvalidCertificate(UnknownIssuer) => "Цепочка не ведёт к доверенному корню",
        _ => "Цепочка не подтверждена политикой WebPKI",
    }
}

fn details(output: &mut Output, peer: &Peer) -> Result<(), Error> {
    let section = "Сертификат сервера";
    let (_, leaf) = parse_x509_certificate(peer.chain[0].as_ref()).map_err(|_| {
        error(
            "tls_invalid_certificate",
            Category::PartialFailure,
            "Не удалось прочитать сертификат X.509.",
        )
    })?;
    output.row(section, "Subject", short(leaf.subject()));
    output.row(section, "Issuer", short(leaf.issuer()));
    output.row(
        section,
        "Серийный номер",
        short(leaf.raw_serial_as_string()),
    );
    output.row(
        section,
        "SHA-256 Fingerprint",
        Sha256::digest(peer.chain[0].as_ref())
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(":"),
    );
    let times = leaf.validity();
    let now = ASN1Time::now().timestamp();
    let remains = times.not_after.timestamp() - now;
    output.row(section, "Начало действия", short(times.not_before));
    output.row(section, "Окончание действия", short(times.not_after));
    output.row(
        section,
        "Срок действия",
        if now < times.not_before.timestamp() {
            "Ещё не начался"
        } else if remains < 0 {
            "Истёк"
        } else {
            "В пределах срока действия"
        },
    );
    output.row(section, "Осталось полных дней", remains.max(0) / 86_400);
    let signature = &leaf.signature_algorithm.algorithm;
    let oid = signature.to_id_string();
    let signature_name = match oid.as_str() {
        "1.2.840.113549.1.1.10" => "RSA-PSS",
        "1.2.840.113549.1.1.11" => "RSA/SHA-256",
        "1.2.840.113549.1.1.12" => "RSA/SHA-384",
        "1.2.840.113549.1.1.13" => "RSA/SHA-512",
        "1.2.840.10045.4.3.2" => "ECDSA/SHA-256",
        "1.2.840.10045.4.3.3" => "ECDSA/SHA-384",
        "1.2.840.10045.4.3.4" => "ECDSA/SHA-512",
        "1.3.101.112" => "Ed25519",
        _ => "",
    };
    output.row(
        section,
        "Алгоритм подписи",
        if signature_name.is_empty() {
            oid
        } else {
            format!("{signature_name} · {oid}")
        },
    );
    let key = leaf.public_key();
    let kind = match key.parsed() {
        Ok(public_key) => {
            use x509_parser::public_key::PublicKey::*;
            let name = match &public_key {
                RSA(_) => "RSA",
                EC(_) => "EC",
                DSA(_) => "DSA",
                _ => "OID",
            };
            let size = public_key.key_size();
            if size > 0 {
                format!("{name} · {size} бит · {}", key.algorithm.algorithm)
            } else {
                key.algorithm.algorithm.to_string()
            }
        }
        Err(_) => key.algorithm.algorithm.to_string(),
    };
    output.row(section, "Публичный ключ", kind);
    if let Ok(Some(san)) = leaf.subject_alternative_name() {
        for entry in san.value.general_names.iter().take(96) {
            output.row("Альтернативные имена", "SAN", short(entry));
        }
    }
    for (index, der) in peer.chain.iter().enumerate() {
        if let Ok((_, cert)) = parse_x509_certificate(der.as_ref()) {
            output.row(
                "Цепочка от сервера",
                format!("Сертификат {}", index + 1),
                short(cert.subject()),
            );
        }
    }
    Ok(())
}

pub(super) async fn inspect(input: &str) -> Result<Output, Error> {
    let Target { host, port } = target(input)?;
    let name = ServerName::try_from(host.clone()).map_err(|_| invalid("Неверное имя узла TLS."))?;
    let addresses = lookup_host((host.as_str(), port)).await.map_err(|_| {
        error(
            "tls_dns",
            Category::DependencyUnavailable,
            "Не удалось разрешить имя для TLS.",
        )
    })?;
    let mut stream = None;
    let mut timed_out = false;
    for address in addresses.take(8) {
        match tokio::time::timeout(
            std::time::Duration::from_secs(2),
            TcpStream::connect(address),
        )
        .await
        {
            Ok(Ok(socket)) => {
                stream = Some(socket);
                break;
            }
            Err(_) => timed_out = true,
            Ok(Err(_)) => {}
        }
    }
    let stream = stream.ok_or_else(|| {
        if timed_out {
            return error(
                "tls_connect_timeout",
                Category::Timeout,
                "HTTPS-узел не ответил вовремя.",
            );
        }
        error(
            "tls_connection",
            Category::DependencyUnavailable,
            "Не удалось подключиться к указанному HTTPS-узлу.",
        )
    })?;
    let roots = tokio::task::spawn_blocking(|| roots(rustls_native_certs::load_native_certs))
        .await
        .map_err(|_| {
            error(
                "tls_trust_worker",
                Category::DependencyUnavailable,
                "Чтение доверенных корней Windows прервано.",
            )
        })??;
    let provider = Arc::new(ring::default_provider());
    let verifier =
        WebPkiServerVerifier::builder_with_provider(Arc::clone(&roots), Arc::clone(&provider))
            .build()
            .map_err(|_| {
                error(
                    "tls_trust_store",
                    Category::DependencyUnavailable,
                    "Не удалось создать проверку доверия TLS.",
                )
            })?;
    let capture = Arc::new(Capture {
        verifier,
        roots,
        algorithms: provider.signature_verification_algorithms,
        report: Mutex::new(None),
    });
    let connection = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| {
            error(
                "tls_configuration",
                Category::InternalError,
                "Не удалось настроить TLS.",
            )
        })?
        .dangerous()
        .with_custom_certificate_verifier(capture.clone())
        .with_no_client_auth();
    let handshake = TlsConnector::from(Arc::new(connection))
        .connect(name, stream)
        .await;
    let peer = capture
        .report
        .lock()
        .ok()
        .and_then(|mut report| report.take());
    let peer = peer.ok_or_else(|| {
        error(
            "tls_handshake",
            Category::DependencyUnavailable,
            "TLS завершился до получения читаемого сертификата.",
        )
    })?;
    let mut output = Output::default();
    let section = "TLS";
    output.row(section, "Узел", host);
    output.row(section, "Порт", port);
    let hostname = if peer.name.is_ok() {
        "Имя совпадает"
    } else {
        "Несовпадение имени хоста"
    };
    output.row(section, "Имя хоста", hostname);
    output.row(
        section,
        "Доверие",
        peer.trust
            .as_ref()
            .map_or_else(trust_error, |_| "Цепочка доверена по корням Windows"),
    );
    output.row(
        section,
        "Проверка отзыва",
        if peer.has_ocsp {
            "Сервер прислал OCSP, проверка статуса отзыва не выполнялась"
        } else {
            "Недоступна · OCSP / CRL не запрашивались"
        },
    );
    output.tls_verified = Some(handshake.is_ok());
    match handshake {
        Ok(stream) => {
            let (_, tls) = stream.get_ref();
            output.row(
                section,
                "TLS",
                format!(
                    "{:?}",
                    tls.protocol_version()
                        .unwrap_or(rustls::ProtocolVersion::Unknown(0))
                ),
            );
            if let Some(suite) = tls.negotiated_cipher_suite() {
                output.row(section, "Cipher suite", format!("{:?}", suite.suite()));
            }
            output.row(
                section,
                "Рукопожатие",
                "Имя, сроки и цепочка проверены. Статус отзыва недоступен.",
            );
        }
        Err(_) => {
            output.row(section, "Рукопожатие", "TLS-соединение не установлено");
            output
                .warnings
                .push("Сертификат получен, TLS-соединение не установлено.".into());
        }
    }
    details(&mut output, &peer)?;
    Ok(output)
}

#[test]
fn tls_keeps_only_endpoint_and_handles_idn() {
    let input = target("https://пример.рф:443/path?token=private").unwrap();
    assert_eq!(input.host, "xn--e1afmkfd.xn--p1ai");
    assert_eq!(input.port, 443);
    assert!(target("https://guest:password@example.org/").is_err());
    assert!(target("http://example.org").is_err());
}

#[test]
fn reloads_trust_store_on_each_inspection_and_recovers_after_failure() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let valid = STANDARD.decode(concat!(
        "MIIBmjCCAUGgAwIBAgIUfEIfkrtHCbk7NoZ1K3il6WDofnUwCgYIKoZIzj0EAwIwIzEhMB8GA1UEAwwYQVVST1JBIHN5bnRoZXRpYyBmaXh0dXJlMB4XDTI2MTIwNDE1MTE1NVoXDTI2MTIwNTE1MTE1NVowIzEhMB8GA1UEAwwYQVVST1JBIHN5bnRoZXRpYyBmaXh0dXJl",
        "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEvyB0iMTWkaAkH6t3KW/Bq7TQnZE897SBZM/y25y4YrbJv9GEvyPCa6Fm0ixSp6hJt+Tcedc/f3gYAm3nf22PwKNTMFEwHQYDVR0OBBYEFHbxXygn5xcJ3tVZtS/jdHNeuVL9MB8GA1UdIwQYMBaAFHbxXygn5xcJ3tVZtS/jdHNeuVL9",
        "MA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDRwAwRAIgBRcXKFQua+252DW8KFRSjRU5Kf373zXjm5jV2lNKFRYCIEp+hJMBN1LjbERQj4yuQchpTLb3dDPh5mhOHO7k71C3"
    )).unwrap();
    let mut loads = 0;
    let mut read = |certs| {
        roots(|| {
            loads += 1;
            let mut result = rustls_native_certs::CertificateResult::default();
            result.certs = certs;
            result
        })
    };
    assert!(read(vec![]).is_err());
    assert_eq!(read(vec![valid.clone().into()]).unwrap().len(), 1);
    assert!(read(vec![valid.into(), vec![0xff].into()]).is_err());
    assert_eq!(loads, 3);
}
