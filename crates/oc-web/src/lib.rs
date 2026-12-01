//! A careful `GET` to the open internet, shared by link cards (ADR-0077) and updates (ADR-0082).
//!
//! Everything here treats the internet as hostile: only public addresses (checked after name
//! resolution and on every redirect, then connected to directly), no logins in addresses, no
//! step down from `https` to `http`, limits on redirects and on time to connect. What a body
//! may weigh and how long the whole may take is the caller's to say.

mod address;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::header::{
    ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HOST,
    LOCATION, USER_AGENT,
};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use oc_tls::Trust;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
pub use url::Url;

pub use address::is_public;

/// Each attempt to connect, of a name's several addresses.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_REDIRECTS: usize = 5;

/// Why nothing came.
#[derive(Debug)]
pub enum WebError {
    /// Not an address of the web, or one with a login in it.
    BadUrl,
    /// It leads to a computer that is not on the open internet.
    NotPublic,
    /// Too many redirects, or one that makes no sense or steps down to `http`.
    Redirects,
    /// The site cannot be reached or answered with an error.
    Unreachable(io::Error),
}

impl From<io::Error> for WebError {
    fn from(e: io::Error) -> Self {
        Self::Unreachable(e)
    }
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadUrl => f.write_str("not an address of the web"),
            Self::NotPublic => f.write_str("not on the open internet"),
            Self::Redirects => f.write_str("too many or bad redirects"),
            Self::Unreachable(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for WebError {}

/// A link is fetchable only if it is `http(s)` and carries no login: a link like
/// `https://bank@evil.example` is made to mislead, and a password must not be sent anywhere.
///
/// # Errors
/// [`WebError::BadUrl`] for anything else.
pub fn parse(link: &str) -> Result<Url, WebError> {
    let url = Url::parse(link).map_err(|_| WebError::BadUrl)?;
    let web = matches!(url.scheme(), "http" | "https");
    if !web || !url.username().is_empty() || url.password().is_some() || url.host().is_none() {
        return Err(WebError::BadUrl);
    }
    Ok(url)
}

/// A fetch's rules. Tests bring their own `allowed`: they have only loopback to talk to.
pub struct Fetcher {
    /// Which addresses may be connected to.
    pub allowed: fn(IpAddr) -> bool,
    /// Whose certificates are believed.
    pub trust: Trust,
    /// What the app says it is: sites answer differently to what looks like nothing.
    pub agent: &'static str,
}

impl Fetcher {
    /// The open internet, its certificates checked against the system's.
    #[must_use]
    pub fn internet(agent: &'static str) -> Self {
        Self {
            allowed: is_public,
            trust: Trust::of(None),
            agent,
        }
    }

    /// `GET`, following redirects, each checked like the first, to a successful answer.
    ///
    /// # Errors
    /// See [`WebError`]; an answer other than success is [`WebError::Unreachable`].
    pub async fn get(&self, mut url: Url, accept: &str) -> Result<Answer, WebError> {
        for _ in 0..=MAX_REDIRECTS {
            let response = self.request(&url, accept).await?;
            let status = response.status();
            if status.is_redirection() {
                let location = header(&response, LOCATION).ok_or(WebError::Redirects)?;
                let next = url.join(location).map_err(|_| WebError::Redirects)?;
                if url.scheme() == "https" && next.scheme() != "https" {
                    return Err(WebError::Redirects);
                }
                url = parse(next.as_str())?;
                continue;
            }
            if !status.is_success() {
                return Err(io::Error::other(format!("HTTP {status}")).into());
            }
            return Ok(Answer {
                content_type: header(&response, CONTENT_TYPE).unwrap_or("").to_owned(),
                length: header(&response, CONTENT_LENGTH).and_then(|v| v.parse().ok()),
                // Asked for none; an answer compressed anyway cannot be read.
                encoded: header(&response, CONTENT_ENCODING).is_some_and(|e| e != "identity"),
                url,
                body: response.into_body(),
            });
        }
        Err(WebError::Redirects)
    }

    /// One request over a fresh connection to an allowed address of `url`'s host.
    async fn request(&self, url: &Url, accept: &str) -> Result<Response<Incoming>, WebError> {
        let host = url.host_str().ok_or(WebError::BadUrl)?;
        let port = url.port_or_known_default().ok_or(WebError::BadUrl)?;
        let tcp = self.connect(host, port).await?;
        let authority = url
            .port()
            .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let request = Request::builder()
            .uri(path)
            .header(HOST, authority)
            .header(USER_AGENT, self.agent)
            .header(ACCEPT, accept)
            .header(ACCEPT_LANGUAGE, "ru,en;q=0.8")
            .header(ACCEPT_ENCODING, "identity")
            .body(Empty::<Bytes>::new())
            .map_err(|e| io::Error::other(e.to_string()))?;
        if url.scheme() == "https" {
            let name = self.trust.server_name(host).map_err(|_| WebError::BadUrl)?;
            let tls = TlsConnector::from(self.trust.client_config())
                .connect(name, tcp)
                .await?;
            exchange(tls, request).await
        } else {
            exchange(tcp, request).await
        }
    }

    /// Resolves first and connects to the very addresses checked, so a name cannot change its
    /// answer in between. One private address among public ones refuses the name.
    async fn connect(&self, host: &str, port: u16) -> Result<TcpStream, WebError> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
        if addresses.is_empty() || !addresses.iter().all(|a| (self.allowed)(a.ip())) {
            return Err(WebError::NotPublic);
        }
        let mut last = io::Error::from(io::ErrorKind::NotConnected);
        for address in addresses {
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
                Ok(Ok(tcp)) => return Ok(tcp),
                Ok(Err(e)) => last = e,
                Err(e) => last = io::Error::new(io::ErrorKind::TimedOut, e),
            }
        }
        Err(last.into())
    }
}

fn header<B>(response: &Response<B>, name: hyper::header::HeaderName) -> Option<&str> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
}

async fn exchange<S>(
    stream: S,
    request: Request<Empty<Bytes>>,
) -> Result<Response<Incoming>, WebError>
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(io::Error::other)?;
    // Drives the connection; ends when the response is read and the request dropped.
    tokio::spawn(connection);
    Ok(sender
        .send_request(request)
        .await
        .map_err(io::Error::other)?)
}

/// A successful answer, its body not read yet.
pub struct Answer {
    /// Where it finally came from.
    pub url: Url,
    /// Its `Content-Type`, empty if none.
    pub content_type: String,
    /// Its `Content-Length`, if it said.
    pub length: Option<u64>,
    /// Compressed although nobody asked: the body cannot be read.
    pub encoded: bool,
    body: Incoming,
}

impl Answer {
    /// The next piece of the body; `None` at its end.
    ///
    /// # Errors
    /// The connection broke.
    pub async fn chunk(&mut self) -> Option<io::Result<Bytes>> {
        loop {
            match self.body.frame().await? {
                Ok(frame) => {
                    if let Ok(data) = frame.into_data() {
                        return Some(Ok(data));
                    }
                }
                Err(e) => return Some(Err(io::Error::other(e))),
            }
        }
    }

    /// The body up to `limit` bytes; the rest is not read.
    ///
    /// # Errors
    /// The connection broke.
    pub async fn read_up_to(mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        while let Some(data) = self.chunk().await {
            bytes.extend_from_slice(&data?);
            if bytes.len() >= limit {
                bytes.truncate(limit);
                break;
            }
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_web_without_logins_is_parsed() {
        assert!(parse("https://example.com/a?b").is_ok());
        assert!(parse("http://example.com/").is_ok());
        for link in [
            "ftp://example.com/",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "https://bank@evil.example/",
            "https://user:password@example.com/",
            "not a link",
        ] {
            assert!(matches!(parse(link), Err(WebError::BadUrl)), "{link}");
        }
    }
}
