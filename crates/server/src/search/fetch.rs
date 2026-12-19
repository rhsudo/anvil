//! Guarded fetch: plain HTTP GETs under the egress guard, returning raw HTML or Markdown.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;

use anvil_core::search::{ExtractedPage, extract_markdown, is_refused_host, is_refused_ip};
use futures::StreamExt;
use reqwest::Url;
use reqwest::header::LOCATION;
use reqwest::redirect::Policy;
use url::Host;

/// Total deadline for a fetch, redirects included.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Largest decompressed response body accepted.
pub const FETCH_MAX_BYTES: usize = 5 * 1024 * 1024;
/// Most redirects followed before refusing.
pub const FETCH_MAX_REDIRECTS: usize = 5;

/// Why one URL's fetch failed. Every failure belongs to that URL; other URLs in the same call are unaffected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    InvalidUrl,
    UnsupportedScheme,
    RefusedHost,
    RefusedAddress,
    ResolveFailed,
    TooManyRedirects,
    Timeout,
    TooLarge,
    HttpStatus(u16),
    Transport,
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::InvalidUrl => f.write_str("invalid URL"),
            FetchError::UnsupportedScheme => f.write_str("only http and https are supported"),
            FetchError::RefusedHost => f.write_str("this host is refused"),
            FetchError::RefusedAddress => f.write_str("this address is refused"),
            FetchError::ResolveFailed => f.write_str("the host could not be resolved"),
            FetchError::TooManyRedirects => f.write_str("too many redirects"),
            FetchError::Timeout => f.write_str("the fetch timed out"),
            FetchError::TooLarge => f.write_str("the page is too large"),
            FetchError::HttpStatus(status) => write!(f, "HTTP {status}"),
            FetchError::Transport => f.write_str("the request failed"),
        }
    }
}

/// The first page's HTML and the final URL after redirects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedHtml {
    pub url: String,
    pub html: String,
}

/// One HTTP hop's reply, with the decompressed body. The transport enforces the byte cap while streaming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportResponse {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

pub trait Resolver: Send + Sync + 'static {
    fn resolve(
        &self,
        host: String,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, FetchError>> + Send>>;
}

pub trait Transport: Send + Sync + 'static {
    fn get(
        &self,
        url: Url,
        addrs: Vec<SocketAddr>,
    ) -> Pin<Box<dyn Future<Output = Result<TransportResponse, FetchError>> + Send>>;
}

/// Raw HTML fetch, used by the actor and the postsearch enrichers.
pub trait Fetcher: Send + Sync + 'static {
    fn fetch_html(
        &self,
        url: String,
    ) -> Pin<Box<dyn Future<Output = Result<FetchedHtml, FetchError>> + Send>>;
}

/// The guarded fetch client: resolves and checks the host, pins the validated addresses in the transport, re-checks
/// every redirect hop, and enforces the timeout, redirect and size limits.
#[derive(Clone)]
pub struct FetchClient<R, T> {
    resolver: R,
    transport: T,
}

impl<R: Resolver, T: Transport> FetchClient<R, T> {
    pub fn with(resolver: R, transport: T) -> Self {
        Self {
            resolver,
            transport,
        }
    }

    /// Fetches the page's HTML under the guard.
    pub async fn fetch_html(&self, url: &str) -> Result<FetchedHtml, FetchError> {
        tokio::time::timeout(FETCH_TIMEOUT, self.fetch_html_inner(url))
            .await
            .map_err(|_| FetchError::Timeout)?
    }

    /// Fetches the page under the guard and extracts its main content as Markdown.
    pub async fn fetch(&self, url: &str) -> Result<ExtractedPage, FetchError> {
        let fetched = self.fetch_html(url).await?;
        Ok(extract_markdown(&fetched.html, &fetched.url))
    }

    async fn fetch_html_inner(&self, input: &str) -> Result<FetchedHtml, FetchError> {
        let mut current = Url::parse(input).map_err(|_| FetchError::InvalidUrl)?;
        let mut redirects = 0usize;
        loop {
            let addrs = self.validated_addresses(&current).await?;
            let response = self.transport.get(current.clone(), addrs).await?;
            if (300..400).contains(&response.status)
                && response.status != 304
                && let Some(location) = response.location.as_deref()
            {
                if redirects >= FETCH_MAX_REDIRECTS {
                    return Err(FetchError::TooManyRedirects);
                }
                current = current.join(location).map_err(|_| FetchError::InvalidUrl)?;
                redirects += 1;
                continue;
            }
            if !(200..300).contains(&response.status) {
                return Err(FetchError::HttpStatus(response.status));
            }
            if response.body.len() > FETCH_MAX_BYTES {
                return Err(FetchError::TooLarge);
            }
            let html = String::from_utf8_lossy(&response.body).into_owned();
            return Ok(FetchedHtml {
                url: current.to_string(),
                html,
            });
        }
    }

    async fn validated_addresses(&self, url: &Url) -> Result<Vec<SocketAddr>, FetchError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(FetchError::UnsupportedScheme);
        }
        let port = url.port_or_known_default().ok_or(FetchError::InvalidUrl)?;
        let host = url.host().ok_or(FetchError::InvalidUrl)?;
        match host {
            Host::Ipv4(ip) => {
                if is_refused_ip(IpAddr::V4(ip)) {
                    return Err(FetchError::RefusedAddress);
                }
                Ok(vec![SocketAddr::new(IpAddr::V4(ip), port)])
            }
            Host::Ipv6(ip) => {
                if is_refused_ip(IpAddr::V6(ip)) {
                    return Err(FetchError::RefusedAddress);
                }
                Ok(vec![SocketAddr::new(IpAddr::V6(ip), port)])
            }
            Host::Domain(domain) => {
                if is_refused_host(domain) {
                    return Err(FetchError::RefusedHost);
                }
                let ips = self.resolver.resolve(domain.to_owned()).await?;
                if ips.is_empty() {
                    return Err(FetchError::ResolveFailed);
                }
                if ips.iter().any(|ip| is_refused_ip(*ip)) {
                    return Err(FetchError::RefusedAddress);
                }
                Ok(ips
                    .into_iter()
                    .map(|ip| SocketAddr::new(ip, port))
                    .collect())
            }
        }
    }
}

impl<R, T> Fetcher for FetchClient<R, T>
where
    R: Resolver + Clone,
    T: Transport + Clone,
{
    fn fetch_html(
        &self,
        url: String,
    ) -> Pin<Box<dyn Future<Output = Result<FetchedHtml, FetchError>> + Send>> {
        let client = self.clone();
        Box::pin(async move { client.fetch_html(&url).await })
    }
}

#[derive(Clone, Copy, Default)]
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve(
        &self,
        host: String,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, FetchError>> + Send>> {
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|_| FetchError::ResolveFailed)?;
            Ok(addrs.map(|addr| addr.ip()).collect())
        })
    }
}

#[derive(Clone, Copy, Default)]
pub struct ReqwestTransport;

impl Transport for ReqwestTransport {
    fn get(
        &self,
        url: Url,
        addrs: Vec<SocketAddr>,
    ) -> Pin<Box<dyn Future<Output = Result<TransportResponse, FetchError>> + Send>> {
        Box::pin(async move {
            let mut builder = reqwest::Client::builder()
                .redirect(Policy::none())
                .timeout(FETCH_TIMEOUT)
                .default_headers(super::engines::headers());
            match url.host() {
                Some(Host::Domain(domain)) => {
                    // Keep the hostname in the URL for TLS SNI and certificate checks, while connecting only to the
                    // addresses validated above. A fresh client per hop avoids reusing a pooled connection from
                    // another hop's validated address.
                    builder = builder.resolve_to_addrs(domain, &addrs);
                }
                Some(_) => {}
                None => return Err(FetchError::InvalidUrl),
            }
            let client = builder.build().map_err(|_| FetchError::Transport)?;
            let response = client.get(url).send().await.map_err(map_reqwest_error)?;
            let status = response.status().as_u16();
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let mut stream = response.bytes_stream();
            let mut body = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(map_reqwest_error)?;
                if body.len() + chunk.len() > FETCH_MAX_BYTES {
                    return Err(FetchError::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(TransportResponse {
                status,
                location,
                body,
            })
        })
    }
}

fn map_reqwest_error(error: reqwest::Error) -> FetchError {
    if error.is_timeout() {
        FetchError::Timeout
    } else {
        FetchError::Transport
    }
}

pub type HttpFetch = FetchClient<SystemResolver, ReqwestTransport>;

impl HttpFetch {
    pub fn new() -> Self {
        FetchClient::with(SystemResolver, ReqwestTransport)
    }
}

impl Default for HttpFetch {
    fn default() -> Self {
        Self::new()
    }
}
