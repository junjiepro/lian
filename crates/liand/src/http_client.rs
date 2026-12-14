//! Bounded HTTP/1.1 requests with verified TLS, HTTP/HTTPS env proxy (`CONNECT`), and no pool.
use std::io;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{ready, Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use axum::body::Bytes;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use base64::Engine as _;
use http_body_util::{BodyExt, Full};
use rustls::pki_types::ServerName;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_PROXY_HEADER_BYTES: usize = 16 * 1024;

#[derive(Clone)]
pub struct HttpClient {
    tls: Arc<rustls::ClientConfig>,
    timeout: Duration,
    follow_safe_redirects: bool,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new(Duration::from_secs(10))
    }
}

impl HttpClient {
    pub fn new(timeout: Duration) -> Self {
        static TLS: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
        let tls = TLS.get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            // The mandated ring-only provider is deprecated upstream for lacking PQ TLS.
            #[allow(deprecated)]
            let provider = rustls::crypto::ring::default_provider();
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .expect("ring supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        });
        Self {
            tls: tls.clone(),
            timeout,
            follow_safe_redirects: false,
        }
    }

    pub fn follow_safe_redirects(mut self, enabled: bool) -> Self {
        self.follow_safe_redirects = enabled;
        self
    }

    pub fn get(&self, url: impl Into<String>) -> RequestBuilder {
        self.request(Method::GET, url.into())
    }

    pub fn post(&self, url: impl Into<String>) -> RequestBuilder {
        self.request(Method::POST, url.into())
    }

    pub fn patch(&self, url: impl Into<String>) -> RequestBuilder {
        self.request(Method::PATCH, url.into())
    }

    pub fn delete(&self, url: impl Into<String>) -> RequestBuilder {
        self.request(Method::DELETE, url.into())
    }

    fn request(&self, method: Method, url: String) -> RequestBuilder {
        RequestBuilder {
            client: self.clone(),
            method,
            url: Url::parse(&url).context("Invalid HTTP URL"),
            headers: HeaderMap::new(),
            body: Bytes::new(),
            timeout: self.timeout,
            max_bytes: DEFAULT_MAX_BYTES,
            error: None,
        }
    }

    async fn send_once(
        &self,
        url: &Url,
        method: &Method,
        headers: &HeaderMap,
        body: &Bytes,
        max_bytes: usize,
    ) -> Result<HttpResponse> {
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "HTTP(S) URL required"
        );
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            "URL credentials are not allowed"
        );
        let proxy = resolve_proxy_url(url)?;
        self.send_with_proxy(url, method, headers, body, max_bytes, proxy.as_ref())
            .await
    }

    async fn send_with_proxy(
        &self,
        url: &Url,
        method: &Method,
        headers: &HeaderMap,
        body: &Bytes,
        max_bytes: usize,
        proxy: Option<&Url>,
    ) -> Result<HttpResponse> {
        let host = url.host_str().context("HTTP URL has no host")?;
        let port = url
            .port_or_known_default()
            .context("HTTP URL has no port")?;
        let connect_host = host.trim_matches(['[', ']']);
        let target = if url.scheme() == "http" && proxy.is_some() {
            // RFC 9112 absolute-form request-target for plaintext HTTP via proxy (no fragment).
            let mut abs = url.clone();
            abs.set_fragment(None);
            abs.to_string()
        } else {
            let mut origin_form = url.path().to_owned();
            if let Some(query) = url.query() {
                origin_form.push('?');
                origin_form.push_str(query);
            }
            origin_form
        };
        let mut request = Request::builder()
            .method(method.clone())
            .uri(target)
            .body(Full::new(body.clone()))?;
        *request.headers_mut() = headers.clone();
        // Proxy credentials belong only on the proxy hop, never on a direct or tunneled request.
        request.headers_mut().remove(header::PROXY_AUTHORIZATION);
        if !request.headers().contains_key(header::HOST) {
            let authority = match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
            request
                .headers_mut()
                .insert(header::HOST, authority.parse()?);
        }
        request
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));

        let mut io: Box<dyn HttpIo> = if let Some(proxy_url) = proxy {
            let io = self.connect_proxy(proxy_url).await?;
            if url.scheme() == "https" {
                open_connect_tunnel(io, proxy_url, connect_host, port).await?
            } else {
                if let Some(auth) = proxy_basic_auth(proxy_url) {
                    request
                        .headers_mut()
                        .insert(header::PROXY_AUTHORIZATION, auth);
                }
                io
            }
        } else {
            Box::new(TcpStream::connect((connect_host, port)).await?)
        };
        if url.scheme() == "https" {
            io = self.connect_tls(io, connect_host).await?;
        }
        read_response(io, request, max_bytes).await
    }

    async fn connect_proxy(&self, proxy: &Url) -> Result<Box<dyn HttpIo>> {
        let host = proxy
            .host_str()
            .context("Proxy URL has no host")?
            .trim_matches(['[', ']']);
        let port = proxy
            .port_or_known_default()
            .context("Proxy URL has no port")?;
        let io: Box<dyn HttpIo> = Box::new(
            TcpStream::connect((host, port))
                .await
                .context("Failed to connect to HTTP proxy")?,
        );
        if proxy.scheme() == "https" {
            self.connect_tls(io, host).await
        } else {
            Ok(io)
        }
    }

    async fn connect_tls(&self, io: Box<dyn HttpIo>, host: &str) -> Result<Box<dyn HttpIo>> {
        let server_name = ServerName::try_from(host.to_owned())?;
        Ok(Box::new(
            TlsConnector::from(self.tls.clone())
                .connect(server_name, io)
                .await?,
        ))
    }
}

trait HttpIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> HttpIo for T {}

pub struct RequestBuilder {
    client: HttpClient,
    method: Method,
    url: Result<Url>,
    headers: HeaderMap,
    body: Bytes,
    timeout: Duration,
    max_bytes: usize,
    error: Option<anyhow::Error>,
}

impl RequestBuilder {
    pub fn header<K, V>(mut self, name: K, value: V) -> Self
    where
        K: TryInto<HeaderName>,
        V: TryInto<HeaderValue>,
    {
        match (name.try_into(), value.try_into()) {
            (Ok(name), Ok(value)) => {
                self.headers.insert(name, value);
            }
            _ => {
                self.error
                    .get_or_insert_with(|| anyhow::anyhow!("Invalid HTTP header"));
            }
        }
        self
    }

    pub fn bearer_auth(self, token: impl AsRef<str>) -> Self {
        self.header(header::AUTHORIZATION, format!("Bearer {}", token.as_ref()))
    }

    pub fn query<K: AsRef<str>, V: AsRef<str>>(mut self, pairs: &[(K, V)]) -> Self {
        if let Ok(url) = &mut self.url {
            url.query_pairs_mut()
                .extend_pairs(pairs.iter().map(|(k, v)| (k.as_ref(), v.as_ref())));
        }
        self
    }

    pub fn json_body(mut self, value: &Value) -> Self {
        match serde_json::to_vec(value) {
            Ok(bytes) => self = self.body(bytes),
            Err(error) => {
                self.error.get_or_insert_with(|| error.into());
            }
        }
        self.header(header::CONTENT_TYPE, "application/json")
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body.into();
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    pub async fn send(self) -> Result<HttpResponse> {
        tokio::time::timeout(self.timeout, self.send_inner())
            .await
            .context("HTTP request timed out")?
    }

    async fn send_inner(mut self) -> Result<HttpResponse> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let mut url = self.url?;
        for hops in 0..=MAX_REDIRECTS {
            let response = self
                .client
                .send_once(
                    &url,
                    &self.method,
                    &self.headers,
                    &self.body,
                    self.max_bytes,
                )
                .await?;
            let status = response.status();
            if !self.client.follow_safe_redirects
                || !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
            {
                return Ok(response);
            }
            let Some(location) = response.headers().get(header::LOCATION) else {
                return Ok(response);
            };
            ensure!(hops < MAX_REDIRECTS, "Too many HTTP redirects");
            let next = url
                .join(location.to_str()?)
                .context("Invalid HTTP redirect URL")?;
            ensure!(
                secure_http_url(&next),
                "HTTPS is required except for loopback; redirect credentials are not allowed"
            );
            // Do not forward session credentials, Supabase API key, or custom Host to another origin.
            if url.origin() != next.origin() {
                // Auth endpoints also carry credentials in JSON; 307/308 must not replay them elsewhere.
                ensure!(
                    !matches!(status.as_u16(), 307 | 308) || self.body.is_empty(),
                    "Cross-origin HTTP redirect with a request body is not allowed"
                );
                for name in [
                    header::AUTHORIZATION,
                    header::COOKIE,
                    header::HOST,
                    header::PROXY_AUTHORIZATION,
                    header::WWW_AUTHENTICATE,
                    HeaderName::from_static("apikey"),
                ] {
                    self.headers.remove(name);
                }
            }
            if matches!(status.as_u16(), 301 | 302 | 303) {
                self.body = Bytes::new();
                for name in [
                    header::CONTENT_LENGTH,
                    header::CONTENT_TYPE,
                    header::TRANSFER_ENCODING,
                    header::CONTENT_ENCODING,
                ] {
                    self.headers.remove(name);
                }
                if self.method != Method::GET && self.method != Method::HEAD {
                    self.method = Method::GET;
                }
            }
            url = next;
        }
        unreachable!("redirect limit is enforced before following")
    }
}

pub struct HttpResponse {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl HttpResponse {
    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub fn bytes(&self) -> &[u8] {
        &self.body
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        Ok(serde_json::from_slice(self.bytes())?)
    }

    pub fn error_for_status(self) -> Result<Self> {
        ensure!(
            !self.status.is_client_error() && !self.status.is_server_error(),
            "HTTP {}",
            self.status
        );
        Ok(self)
    }
}

pub(crate) fn secure_http_url(url: &Url) -> bool {
    url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
}

fn resolve_proxy_url(target: &Url) -> Result<Option<Url>> {
    resolve_proxy_with(target, |key| std::env::var(key).ok())
}

fn resolve_proxy_with(
    target: &Url,
    mut env: impl FnMut(&str) -> Option<String>,
) -> Result<Option<Url>> {
    let host = target.host_str().context("HTTP URL has no host")?;
    let port = target
        .port_or_known_default()
        .context("HTTP URL has no port")?;
    let no_proxy = env("NO_PROXY")
        .or_else(|| env("no_proxy"))
        .unwrap_or_default();
    if matches_no_proxy(host, port, &no_proxy) {
        return Ok(None);
    }
    // CGI request headers can populate HTTP_PROXY; do not trust that spelling in CGI.
    let cgi = env("REQUEST_METHOD").is_some();
    let keys: &[&str] = if target.scheme() == "https" {
        &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
    } else {
        &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    };
    for key in keys {
        if cgi && *key == "HTTP_PROXY" {
            continue;
        }
        let Some(raw) = env(key) else {
            continue;
        };
        let trimmed = raw.trim();
        // Empty values are unset. The first nonempty value is authoritative: fail closed on errors.
        if trimmed.is_empty() {
            continue;
        }
        let candidate = if trimmed.contains("://") {
            trimmed.to_owned()
        } else {
            format!("http://{trimmed}")
        };
        let parsed = Url::parse(&candidate).context("Invalid HTTP proxy URL")?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https"),
            "Unsupported proxy scheme; HTTP(S) proxy required"
        );
        ensure!(
            parsed.host_str().is_some()
                && parsed.port_or_known_default().is_some()
                && parsed.path() == "/"
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "Invalid HTTP proxy URL"
        );
        return Ok(Some(parsed));
    }
    Ok(None)
}

fn matches_no_proxy(host: &str, port: u16, no_proxy: &str) -> bool {
    let host = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    no_proxy.split(',').any(|entry| {
        let entry = entry.trim();
        if entry == "*" {
            return true;
        }
        let Some((rule, rule_port)) = no_proxy_rule(entry) else {
            return false;
        };
        if rule_port.is_some_and(|p| p != port) {
            return false;
        }
        let rule = rule
            .trim_start_matches('.')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            if let Some((network, prefix)) = rule.split_once('/') {
                let (Ok(network), Ok(prefix)) = (network.parse(), prefix.parse::<u32>()) else {
                    return false;
                };
                return match (ip, network) {
                    (std::net::IpAddr::V4(ip), std::net::IpAddr::V4(network)) if prefix <= 32 => {
                        prefix == 0
                            || u32::from(ip) >> (32 - prefix) == u32::from(network) >> (32 - prefix)
                    }
                    (std::net::IpAddr::V6(ip), std::net::IpAddr::V6(network)) if prefix <= 128 => {
                        prefix == 0
                            || u128::from(ip) >> (128 - prefix)
                                == u128::from(network) >> (128 - prefix)
                    }
                    _ => false,
                };
            }
            return rule
                .parse::<std::net::IpAddr>()
                .is_ok_and(|rule| rule == ip);
        }
        !rule.is_empty()
            && (host == rule
                || host
                    .strip_suffix(&rule)
                    .is_some_and(|prefix| prefix.ends_with('.')))
    })
}

fn no_proxy_rule(entry: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = entry.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        host.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':')?.parse().ok()?)
        };
        Some((host, port))
    } else if entry.matches(':').count() == 1 {
        let (host, port) = entry.split_once(':')?;
        Some((host, Some(port.parse().ok()?)))
    } else {
        Some((entry, None))
    }
}

fn proxy_basic_auth(proxy: &Url) -> Option<HeaderValue> {
    if proxy.username().is_empty() && proxy.password().is_none() {
        return None;
    }
    let mut raw: Vec<u8> = percent_encoding::percent_decode_str(proxy.username()).collect();
    raw.push(b':');
    raw.extend(percent_encoding::percent_decode_str(
        proxy.password().unwrap_or(""),
    ));
    let mut value = HeaderValue::from_str(&format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    ))
    .expect("base64 is a valid HTTP header");
    value.set_sensitive(true);
    Some(value)
}

async fn open_connect_tunnel<T: AsyncRead + AsyncWrite + Unpin>(
    mut tcp: T,
    proxy: &Url,
    target_host: &str,
    target_port: u16,
) -> Result<T> {
    let authority = if target_host.contains(':') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    let mut req = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: Keep-Alive\r\n"
    );
    if let Some(auth) = proxy_basic_auth(proxy) {
        req.push_str("Proxy-Authorization: ");
        req.push_str(auth.to_str()?);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes()).await?;
    tcp.flush().await?;

    // Read 1 byte at a time until \r\n\r\n so zero bytes of the inner TLS handshake are over-read.
    let mut resp = Vec::with_capacity(128);
    let mut byte = [0u8; 1];
    while !resp.ends_with(b"\r\n\r\n") {
        ensure!(
            resp.len() < MAX_PROXY_HEADER_BYTES,
            "Proxy CONNECT response header exceeded {MAX_PROXY_HEADER_BYTES} bytes"
        );
        let n = tcp.read(&mut byte).await?;
        ensure!(n > 0, "HTTP proxy closed connection during CONNECT");
        resp.push(byte[0]);
    }
    let mut headers = [httparse::EMPTY_HEADER; 128];
    let mut parsed = httparse::Response::new(&mut headers);
    ensure!(
        matches!(parsed.parse(&resp).context("Malformed HTTP proxy CONNECT response")?,
        httparse::Status::Complete(n) if n == resp.len()),
        "Incomplete HTTP proxy CONNECT response"
    );
    let code = parsed
        .code
        .context("HTTP proxy CONNECT response has no status")?;
    ensure!(
        (200..300).contains(&code),
        "HTTP proxy CONNECT failed: HTTP {code}"
    );
    Ok(tcp)
}

async fn read_response<T>(
    io: T,
    request: Request<Full<Bytes>>,
    max_bytes: usize,
) -> Result<HttpResponse>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo(io)).await?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    });
    let _guard = ConnectionGuard(driver.abort_handle());
    let response = sender.send_request(request).await?;
    let (parts, mut incoming) = response.into_parts();
    let mut body = Vec::new();
    while let Some(frame) = incoming.frame().await {
        if let Ok(data) = frame?.into_data() {
            ensure!(
                data.len() <= max_bytes - body.len(),
                "HTTP response exceeds {max_bytes} bytes"
            );
            body.extend_from_slice(&data);
        }
    }
    Ok(HttpResponse {
        status: parts.status,
        headers: parts.headers,
        body,
    })
}

// Abort even when a timeout/size error drops the request future: no orphan sockets.
struct ConnectionGuard(tokio::task::AbortHandle);
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct TokioIo<T>(T);
impl<T: AsyncRead + Unpin> hyper::rt::Read for TokioIo<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        mut buf: hyper::rt::ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        // SAFETY: ReadBuf tracks initialized bytes, and only its filled region is advanced.
        let n = unsafe {
            let mut read = ReadBuf::uninit(buf.as_mut());
            ready!(Pin::new(&mut self.get_mut().0).poll_read(cx, &mut read))?;
            read.filled().len()
        };
        unsafe {
            buf.advance(n);
        }
        Poll::Ready(Ok(()))
    }
}
impl<T: AsyncWrite + Unpin> hyper::rt::Write for TokioIo<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn echo(request: axum::extract::Request) -> axum::response::Response {
        use axum::response::IntoResponse;
        let (parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, 1024).await.unwrap();
        json!({
            "method": parts.method.as_str(), "uri": parts.uri.to_string(),
            "host": parts.headers[header::HOST].to_str().unwrap(),
            "connection": parts.headers[header::CONNECTION].to_str().unwrap(),
            "authorization": parts.headers.get(header::AUTHORIZATION).map(|v| v.to_str().unwrap()),
            "apikey": parts.headers.get("apikey").map(|v| v.to_str().unwrap()),
            "cookie": parts.headers.get(header::COOKIE).map(|v| v.to_str().unwrap()),
            "proxy_authorization": parts.headers.get(header::PROXY_AUTHORIZATION).map(|v| v.to_str().unwrap()),
            "content_type": parts.headers.get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap()),
            "body": String::from_utf8_lossy(&body),
        })
        .to_string()
        .into_response()
    }

    #[tokio::test]
    async fn http1_query_json_host_and_ipv6_smoke() {
        let client = HttpClient::default();
        assert!(Arc::ptr_eq(&client.tls, &HttpClient::default().tls));
        assert!(matches!(
            ServerName::try_from("::1").unwrap(),
            ServerName::IpAddress(_)
        ));
        for bind in ["127.0.0.1:0", "[::1]:0"] {
            let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let router = axum::Router::new().route("/echo", axum::routing::any(echo));
            let server = tokio::spawn(async move {
                axum::serve(listener, router).await.unwrap();
            });
            let response = client
                .post(format!("http://{addr}/echo?existing=1#ignored"))
                .query(&[("key", "a &/中文")])
                .bearer_auth("smoke")
                .json_body(&json!({"ok": true}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            let value: Value = response.json().unwrap();
            assert_eq!(value["host"], addr.to_string());
            assert_eq!(value["method"], "POST");
            assert_eq!(value["connection"], "close");
            assert_eq!(value["authorization"], "Bearer smoke");
            assert_eq!(value["content_type"], "application/json");
            assert_eq!(value["body"], r#"{"ok":true}"#);
            assert_eq!(
                value["uri"],
                "/echo?existing=1&key=a+%26%2F%E4%B8%AD%E6%96%87"
            );
            let overridden: Value = client
                .get(format!("http://{addr}/echo"))
                .header(header::HOST, "rebound.invalid")
                .send()
                .await
                .unwrap()
                .json()
                .unwrap();
            assert_eq!(overridden["host"], "rebound.invalid");
            server.abort();
        }
    }

    #[tokio::test]
    async fn redirects_are_opt_in_safe_and_bounded() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new()
            .route("/end", axum::routing::any(echo))
            .route(
                "/found",
                axum::routing::any(|| async { (StatusCode::FOUND, [(header::LOCATION, "/end")]) }),
            )
            .route(
                "/keep",
                axum::routing::any(|| async {
                    (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, "/end")])
                }),
            )
            .route(
                "/loop",
                axum::routing::get(|| async { (StatusCode::FOUND, [(header::LOCATION, "/loop")]) }),
            )
            .route(
                "/unsafe",
                axum::routing::get(|| async {
                    (
                        StatusCode::FOUND,
                        [(header::LOCATION, "http://example.invalid/")],
                    )
                }),
            );
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let client = HttpClient::default();
        assert_eq!(
            client
                .get(format!("{base}/found"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FOUND
        );
        let client = client.follow_safe_redirects(true);
        for (path, method, body) in [("found", "GET", ""), ("keep", "POST", "payload")] {
            let value: Value = client
                .post(format!("{base}/{path}"))
                .body(b"payload".to_vec())
                .bearer_auth("same-origin-session")
                .header("apikey", "same-origin-key")
                .header(header::COOKIE, "session=local")
                .header(header::PROXY_AUTHORIZATION, "must-not-reach-origin")
                .send()
                .await
                .unwrap()
                .json()
                .unwrap();
            assert_eq!(value["method"], method);
            assert_eq!(value["body"], body);
            assert_eq!(value["authorization"], "Bearer same-origin-session");
            assert_eq!(value["apikey"], "same-origin-key");
            assert_eq!(value["cookie"], "session=local");
            assert!(value["proxy_authorization"].is_null());
        }
        for (path, message) in [("loop", "Too many"), ("unsafe", "HTTPS is required")] {
            let error = client
                .get(format!("{base}/{path}"))
                .send()
                .await
                .err()
                .unwrap();
            assert!(error.to_string().contains(message), "{error}");
        }
        server.abort();
        for (url, allowed) in [
            ("https://example.invalid/", true),
            ("http://localhost:1/", true),
            ("http://127.0.0.1:1/", true),
            ("http://[::1]:1/", true),
            ("http://example.invalid/", false),
            ("http://127.0.0.2/", false),
            ("https://user:secret@example.invalid/", false),
            ("http://user@localhost/", false),
            ("ftp://localhost/", false),
        ] {
            assert_eq!(secure_http_url(&Url::parse(url).unwrap()), allowed, "{url}");
        }
    }

    #[tokio::test]
    async fn cross_origin_redirect_strips_session_headers() {
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target.local_addr().unwrap();
        let location = format!("http://{target_addr}/");
        let target_server = tokio::spawn(async move {
            axum::serve(
                target,
                axum::Router::new().route("/", axum::routing::get(echo)),
            )
            .await
            .unwrap();
        });
        let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", origin.local_addr().unwrap());
        let get_location = location.clone();
        let router = axum::Router::new()
            .route(
                "/",
                axum::routing::get(move || {
                    let location = get_location.clone();
                    async move { (StatusCode::FOUND, [(header::LOCATION, location)]) }
                }),
            )
            .route(
                "/keep/{status}",
                axum::routing::any(
                    move |axum::extract::Path(status): axum::extract::Path<u16>| {
                        let location = location.clone();
                        async move {
                            (
                                StatusCode::from_u16(status).unwrap(),
                                [(header::LOCATION, location)],
                            )
                        }
                    },
                ),
            );
        let origin_server = tokio::spawn(async move {
            axum::serve(origin, router).await.unwrap();
        });
        let value: Value = HttpClient::default()
            .follow_safe_redirects(true)
            .get(url.clone())
            .bearer_auth("private-session")
            .header("apikey", "sb-anon-key")
            .header(header::COOKIE, "session=private")
            .header(header::PROXY_AUTHORIZATION, "proxy-secret")
            .header(header::HOST, "origin.custom")
            .send()
            .await
            .unwrap()
            .json()
            .unwrap();
        assert!(value["authorization"].is_null());
        assert!(value["apikey"].is_null());
        assert!(value["cookie"].is_null());
        assert!(value["proxy_authorization"].is_null());
        assert_eq!(value["host"], target_addr.to_string());
        for status in [307, 308] {
            let error = HttpClient::default()
                .follow_safe_redirects(true)
                .post(format!("{url}keep/{status}"))
                .bearer_auth("private-session")
                .json_body(&json!({"refresh_token": "private-body"}))
                .send()
                .await
                .err()
                .unwrap();
            assert!(
                error
                    .to_string()
                    .contains("Cross-origin HTTP redirect with a request body"),
                "{error}"
            );
        }
        target_server.abort();
        origin_server.abort();
    }

    #[tokio::test]
    async fn no_proxy_matching_and_connect_tunnel_smoke() {
        assert!(matches_no_proxy("localhost", 443, "localhost,127.0.0.1"));
        assert!(matches_no_proxy("api.example.com", 443, ".example.com"));
        assert!(matches_no_proxy("example.com", 443, ".example.com"));
        assert!(!matches_no_proxy("badexample.com", 443, "example.com"));
        assert!(matches_no_proxy("db.local", 5432, "db.local:5432"));
        assert!(!matches_no_proxy("db.local", 443, "db.local:5432"));
        assert!(matches_no_proxy("[::1]", 8080, "[::1]:8080"));
        assert!(matches_no_proxy("any.host", 443, "*"));
        assert!(!matches_no_proxy("db.local", 443, "db.local:invalid"));
        assert!(!matches_no_proxy("[::1]", 8080, "[::1]:invalid"));
        assert!(!matches_no_proxy("[::1]", 8080, "[::1]garbage"));
        assert!(matches_no_proxy("API.Example.com.", 443, ".example.COM"));
        assert!(matches_no_proxy("127.0.0.1", 443, "127.0.0.0/8"));
        assert!(!matches_no_proxy("128.0.0.1", 443, "127.0.0.0/8"));
        assert!(matches_no_proxy("[::1]", 443, "::1/128"));
        assert!(!matches_no_proxy("[::2]", 443, "::1/128"));
        assert!(!matches_no_proxy("127.0.0.1", 443, "0.0.1"));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = Url::parse(&format!(
            "http://alice:secret@{}",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                assert!(socket.read_buf(&mut req).await.unwrap() > 0);
            }
            let text = String::from_utf8_lossy(&req).into_owned();
            assert!(text.starts_with("CONNECT example.invalid:443 HTTP/1.1\r\n"));
            assert!(text.contains("Proxy-Authorization: Basic "));
            socket
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\nPING")
                .await
                .unwrap();
        });
        let io = HttpClient::default()
            .connect_proxy(&proxy_url)
            .await
            .unwrap();
        let mut tunnel = open_connect_tunnel(io, &proxy_url, "example.invalid", 443)
            .await
            .unwrap();
        let mut payload = [0u8; 4];
        tunnel.read_exact(&mut payload).await.unwrap();
        assert_eq!(&payload, b"PING");
        server.await.unwrap();
    }

    #[test]
    fn env_proxy_selection_is_explicit_and_fail_closed() {
        let resolve = |url: &str, vars: &[(&str, &str)]| {
            resolve_proxy_with(&Url::parse(url).unwrap(), |key| {
                vars.iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_owned())
            })
        };
        for (url, vars, expected) in [
            (
                "https://origin.invalid/",
                vec![
                    ("HTTPS_PROXY", "proxy.invalid:8080"),
                    ("https_proxy", "http://other.invalid"),
                ],
                Some("http://proxy.invalid:8080/"),
            ),
            (
                "http://origin.invalid/",
                vec![("http_proxy", "https://proxy.invalid")],
                Some("https://proxy.invalid/"),
            ),
            (
                "https://origin.invalid/",
                vec![
                    ("HTTP_PROXY", "http://ignored.invalid"),
                    ("all_proxy", "http://proxy.invalid"),
                ],
                Some("http://proxy.invalid/"),
            ),
            (
                "https://origin.invalid/",
                vec![
                    ("HTTPS_PROXY", " "),
                    ("https_proxy", "http://proxy.invalid"),
                ],
                Some("http://proxy.invalid/"),
            ),
            (
                "http://origin.invalid/",
                vec![
                    ("REQUEST_METHOD", "GET"),
                    ("HTTP_PROXY", "http://untrusted.invalid"),
                    ("http_proxy", "http://proxy.invalid"),
                ],
                Some("http://proxy.invalid/"),
            ),
            (
                "https://api.origin.invalid/",
                vec![
                    ("HTTPS_PROXY", "socks5://proxy.invalid"),
                    ("NO_PROXY", ".origin.invalid"),
                ],
                None,
            ),
            (
                "http://localhost/",
                vec![
                    ("HTTP_PROXY", "http://proxy.invalid"),
                    ("no_proxy", "localhost"),
                ],
                None,
            ),
        ] {
            assert_eq!(
                resolve(url, &vars).unwrap().as_ref().map(Url::as_str),
                expected
            );
        }
        for raw in [
            "socks5://proxy.invalid",
            "http://proxy.invalid/path",
            "http://proxy.invalid?query=1",
            "http://[invalid",
            "http://proxy.invalid:bad",
        ] {
            assert!(resolve(
                "https://origin.invalid/",
                &[
                    ("HTTPS_PROXY", raw),
                    ("ALL_PROXY", "http://fallback.invalid")
                ]
            )
            .is_err());
        }
        let proxy = Url::parse("http://user%40org:p%3Aa%2Bss@proxy.invalid").unwrap();
        assert_eq!(
            proxy_basic_auth(&proxy).unwrap(),
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(b"user@org:p:a+ss")
            )
        );
    }

    #[tokio::test]
    async fn plaintext_proxy_uses_absolute_form_and_hop_auth() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Url::parse(&format!(
            "http://user%40org:p%3Aa%2Bss@{}",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                assert!(socket.read_buf(&mut request).await.unwrap() > 0);
            }
            let mut headers = [httparse::EMPTY_HEADER; 16];
            let mut parsed = httparse::Request::new(&mut headers);
            assert!(parsed.parse(&request).unwrap().is_complete());
            assert_eq!(parsed.path, Some("http://origin.invalid:8080/path?q=1"));
            let get = |name: &str| {
                parsed
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case(name))
                    .unwrap()
                    .value
            };
            assert_eq!(get("host"), b"origin.invalid:8080");
            assert_eq!(
                get("proxy-authorization"),
                format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(b"user@org:p:a+ss")
                )
                .as_bytes()
            );
            assert_eq!(get("authorization"), b"Bearer origin-session");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
        });
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer origin-session"),
        );
        headers.insert(
            header::PROXY_AUTHORIZATION,
            HeaderValue::from_static("stale-proxy-secret"),
        );
        let response = HttpClient::default()
            .send_with_proxy(
                &Url::parse("http://origin.invalid:8080/path?q=1#ignored").unwrap(),
                &Method::GET,
                &headers,
                &Bytes::new(),
                16,
                Some(&proxy),
            )
            .await
            .unwrap();
        assert_eq!(response.bytes(), b"ok");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn connect_rejects_bad_status_headers_and_stalls() {
        for (reply, expected) in [
            (
                b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n".to_vec(),
                "HTTP 407",
            ),
            (b"HTTP/1.9 200 OK\r\n\r\n".to_vec(), "Malformed"),
            (
                b"HTTP/1.1 200 OK\r\nInvalid Header\r\n\r\n".to_vec(),
                "Malformed",
            ),
            (
                [
                    b"HTTP/1.1 200 OK\r\nX: ".as_slice(),
                    &vec![b'a'; MAX_PROXY_HEADER_BYTES],
                ]
                .concat(),
                "exceeded",
            ),
            (Vec::new(), "timed out"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    assert!(socket.read_buf(&mut request).await.unwrap() > 0);
                }
                socket.write_all(&reply).await.unwrap();
                let mut rest = Vec::new();
                let _ = socket.read_to_end(&mut rest).await;
                assert!(rest.is_empty());
            });
            let client = HttpClient::default();
            let result = tokio::time::timeout(
                Duration::from_millis(500),
                client.send_with_proxy(
                    &Url::parse("https://example.invalid/").unwrap(),
                    &Method::GET,
                    &HeaderMap::new(),
                    &Bytes::new(),
                    16,
                    Some(&proxy),
                ),
            )
            .await;
            let error = match result {
                Ok(Err(error)) => error.to_string(),
                Err(_) => "timed out".to_owned(),
                Ok(Ok(_)) => panic!("CONNECT must fail"),
            };
            assert!(error.contains(expected), "{error}");
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn https_proxy_nested_tls_verifies_certificates_and_isolates_auth() {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use tokio_rustls::TlsAcceptor;

        // Public, test-only localhost certificate/key; never added to production roots.
        let cert =
            CertificateDer::from(include_bytes!("../tests/fixtures/localhost-cert.der").to_vec());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            include_bytes!("../tests/fixtures/localhost-key.der").to_vec(),
        ));
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server_config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(server_config));
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let trusted = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );

        for scenario in [
            "ok",
            "untrusted-proxy",
            "wrong-proxy-name",
            "wrong-target-name",
        ] {
            let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin_addr = origin.local_addr().unwrap();
            let target_host = if scenario == "wrong-target-name" {
                "127.0.0.1"
            } else {
                "localhost"
            };
            let target = Url::parse(&format!(
                "https://{target_host}:{}/echo",
                origin_addr.port()
            ))
            .unwrap();
            let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_host = if scenario == "wrong-proxy-name" {
                "127.0.0.1"
            } else {
                "localhost"
            };
            let proxy = Url::parse(&format!(
                "https://proxy-user:proxy-only@{proxy_host}:{}",
                proxy_listener.local_addr().unwrap().port()
            ))
            .unwrap();
            let proxy_rejected = matches!(scenario, "untrusted-proxy" | "wrong-proxy-name");
            let origin_acceptor = acceptor.clone();
            let origin_server = tokio::spawn(async move {
                if proxy_rejected {
                    return;
                }
                let (socket, _) = origin.accept().await.unwrap();
                let result = origin_acceptor.accept(socket).await;
                if scenario == "wrong-target-name" {
                    assert!(
                        result.is_err(),
                        "target TLS must reject the client's certificate alert"
                    );
                    return;
                }
                let mut tls = result.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    assert!(tls.read_buf(&mut request).await.unwrap() > 0);
                }
                let mut headers = [httparse::EMPTY_HEADER; 16];
                let mut parsed = httparse::Request::new(&mut headers);
                assert!(parsed.parse(&request).unwrap().is_complete());
                assert_eq!(parsed.path, Some("/echo"));
                let get = |name: &str| {
                    parsed
                        .headers
                        .iter()
                        .find(|h| h.name.eq_ignore_ascii_case(name))
                        .map(|h| h.value)
                };
                assert_eq!(
                    get("host"),
                    Some(format!("localhost:{}", origin_addr.port()).as_bytes())
                );
                assert_eq!(get("authorization"), Some(b"Bearer origin-only".as_slice()));
                assert!(get("proxy-authorization").is_none());
                tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .await
                    .unwrap();
            });
            let proxy_acceptor = acceptor.clone();
            let expected_authority = format!("{target_host}:{}", origin_addr.port());
            let proxy_server = tokio::spawn(async move {
                let (socket, _) = proxy_listener.accept().await.unwrap();
                let result = proxy_acceptor.accept(socket).await;
                if proxy_rejected {
                    assert!(
                        result.is_err(),
                        "proxy TLS must reject the client's certificate alert"
                    );
                    return;
                }
                let mut tls = result.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    assert!(tls.read_buf(&mut request).await.unwrap() > 0);
                }
                let mut headers = [httparse::EMPTY_HEADER; 16];
                let mut parsed = httparse::Request::new(&mut headers);
                assert!(parsed.parse(&request).unwrap().is_complete());
                assert_eq!(parsed.method, Some("CONNECT"));
                assert_eq!(parsed.path, Some(expected_authority.as_str()));
                assert_eq!(
                    parsed
                        .headers
                        .iter()
                        .find(|h| h.name.eq_ignore_ascii_case("proxy-authorization"))
                        .unwrap()
                        .value,
                    format!(
                        "Basic {}",
                        base64::engine::general_purpose::STANDARD.encode(b"proxy-user:proxy-only")
                    )
                    .as_bytes()
                );
                assert!(!parsed
                    .headers
                    .iter()
                    .any(|h| h.name.eq_ignore_ascii_case("authorization")));
                let mut upstream = TcpStream::connect(origin_addr).await.unwrap();
                tls.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut upstream).await;
            });
            let mut client = HttpClient::default();
            if scenario != "untrusted-proxy" {
                client.tls = trusted.clone();
            }
            let mut headers = HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                HeaderValue::from_static("Bearer origin-only"),
            );
            headers.insert(
                header::PROXY_AUTHORIZATION,
                HeaderValue::from_static("caller-proxy-auth"),
            );
            let response = tokio::time::timeout(
                Duration::from_secs(3),
                client.send_with_proxy(
                    &target,
                    &Method::GET,
                    &headers,
                    &Bytes::new(),
                    16,
                    Some(&proxy),
                ),
            )
            .await
            .unwrap();
            if scenario == "ok" {
                assert_eq!(response.unwrap().bytes(), b"ok");
            } else {
                let error = response.err().unwrap().to_string();
                assert!(error.contains("certificate"), "{scenario}: {error}");
                if scenario == "untrusted-proxy" {
                    assert!(error.contains("UnknownIssuer"), "{error}");
                } else {
                    assert!(
                        error.contains("NotValidForName") || error.contains("not valid for name"),
                        "{error}"
                    );
                }
            }
            tokio::time::timeout(Duration::from_secs(3), proxy_server)
                .await
                .unwrap()
                .unwrap();
            tokio::time::timeout(Duration::from_secs(3), origin_server)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn streaming_limits_and_total_timeout_close_connections() {
        for (reply, limit, expected) in [
            (&b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n3\r\ncde\r\n0\r\n\r\n"[..], 5, "ok"),
            (&b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n"[..], 5, "exceeds"),
            (&b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nx"[..], 100, "timed out"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    assert!(socket.read_buf(&mut request).await.unwrap() > 0);
                }
                socket.write_all(reply).await.unwrap();
                let mut remainder = Vec::new();
                socket.read_to_end(&mut remainder).await.unwrap();
                assert!(remainder.is_empty());
            });
            let result = HttpClient::default().get(url).max_bytes(limit)
                .timeout(Duration::from_millis(200)).send().await;
            match result {
                Ok(response) => {
                    assert_eq!(expected, "ok");
                    assert_eq!(response.bytes(), b"abcde");
                }
                Err(error) => assert!(error.to_string().contains(expected), "{error}"),
            }
            tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
        }
    }
}
