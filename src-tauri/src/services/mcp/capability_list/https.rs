//! Direct, single-origin HTTPS. Only the authenticated name goes into Host/SNI.
use super::*;
use rustls::{
    pki_types::{DnsName, ServerName},
    ClientConfig, RootCertStore,
};
use std::{net::IpAddr, sync::Arc};
use tokio_rustls::{client::TlsStream, TlsConnector};

const MAX_ANSWERS: usize = 64;

pub(super) fn host(raw: &str) -> Result<DnsName<'_>> {
    // Parse only the saved canonical subset. No URL normalization, credentials,
    // IP literals, substitution, other ports, path parameters, search or fragment.
    let name = raw
        .strip_prefix("https://")
        .and_then(|s| s.strip_suffix("/mcp"))
        .ok_or(UnsupportedSource)?;
    let (_, suffix) = name.rsplit_once('.').ok_or(UnsupportedSource)?;
    if name.len() > 253
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        || suffix.len() < 2
        || !suffix.bytes().all(|b| b.is_ascii_lowercase())
        || matches!(
            suffix,
            "alt"
                | "arpa"
                | "corp"
                | "example"
                | "home"
                | "internal"
                | "invalid"
                | "lan"
                | "local"
                | "localdomain"
                | "localhost"
                | "onion"
                | "test"
        )
    {
        return Err(UnsupportedSource);
    }
    DnsName::try_from(name).map_err(|_| UnsupportedSource)
}

pub(super) async fn lookup(absolute: String) -> io::Result<Vec<SocketAddr>> {
    Ok(tokio::net::lookup_host((absolute.as_str(), 443))
        .await?
        .take(MAX_ANSWERS + 1)
        .collect())
}

pub(super) fn pin(answers: &[SocketAddr]) -> Result<SocketAddr> {
    let chosen = answers.first().ok_or(Unavailable)?;
    // Reject the entire set on any mixed or ambiguous resolution.
    if answers.len() > MAX_ANSWERS
        || answers
            .iter()
            .any(|a| *a != SocketAddr::new(a.ip(), 443) || !public(a.ip()))
    {
        return Err(UnsupportedSource);
    }
    Ok(*chosen)
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !v.is_private()
                && !v.is_link_local()
                && !v.is_loopback()
                && !v.is_documentation()
                && !matches!(
                    v.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [168, 63, 129, 16]
                        | [198, 18 | 19, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [192, 31, 196, _]
                        | [192, 52, 193, _]
                        | [192, 175, 48, _]
                )
        }
        IpAddr::V6(v) => {
            // Native global unicast only. Exclude transition, protocol,
            // documentation and special-service address space.
            let [a, b, c, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && !matches!(
                    (a, b, c),
                    (0x2001, 0..=0x1ff | 0xdb8, _)
                        | (0x2002, _, _)
                        | (0x2620, 0x4f, 0x8000)
                        | (0x3fff, 0..=0xfff, _)
                )
        }
    }
}

pub(super) fn roots() -> RootCertStore {
    RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
}

pub(super) async fn secure<S: AsyncRead + AsyncWrite + Unpin>(
    name: DnsName<'_>,
    stream: S,
    roots: RootCertStore,
) -> Result<TlsStream<S>> {
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| Unavailable)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
        .connect(ServerName::DnsName(name.to_owned()), stream)
        .await
        .map_err(|_| Unavailable)
}
