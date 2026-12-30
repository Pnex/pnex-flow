// Licensed under the Apache License, Version 2.0

//! One HTTP/1.1 exchange, as Node.js `http.request` does it for got (D16).
//!
//! The request goes out with the header names exactly as the user wrote them. The response is
//! read with httparse. Without `insecure_parser`, a line that ends with a bare LF is a parse
//! error, as in Node.js. A proxy is always a `CONNECT` tunnel, as `hpagent` makes it.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use base64::Engine as _;
use futures_util::FutureExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;

pub(in super::super) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// A got error: `toString()` is `"{name}: {message}"`, and `code` is the Node.js error code.
#[derive(Debug, Clone)]
pub(in super::super) struct HttpError {
    pub name: &'static str,
    pub message: String,
    pub code: Option<String>,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl HttpError {
    pub fn request(message: impl Into<String>, code: Option<&str>) -> Self {
        HttpError { name: "RequestError", message: message.into(), code: code.map(str::to_owned) }
    }

    fn parse(reason: &str, code: &str) -> Self {
        Self::request(format!("Parse Error: {reason}"), Some(code))
    }

    fn io(err: &std::io::Error, syscall: &str, address: &str) -> Self {
        use std::io::ErrorKind::*;
        let code = match err.kind() {
            ConnectionRefused => "ECONNREFUSED",
            ConnectionReset => "ECONNRESET",
            ConnectionAborted => "ECONNABORTED",
            TimedOut => "ETIMEDOUT",
            BrokenPipe => "EPIPE",
            HostUnreachable => "EHOSTUNREACH",
            NetworkUnreachable => "ENETUNREACH",
            AddrNotAvailable => "EADDRNOTAVAIL",
            _ => return tls_error(err).unwrap_or_else(|| Self::request(err.to_string(), None)),
        };
        let message =
            if address.is_empty() { format!("{syscall} {code}") } else { format!("{syscall} {code} {address}") };
        Self::request(message, Some(code))
    }
}

/// The OpenSSL code and text Node.js gives for a refused server certificate.
fn tls_error(err: &std::io::Error) -> Option<HttpError> {
    let tls = err.get_ref()?.downcast_ref::<rustls::Error>()?;
    let (code, message) = match tls {
        rustls::Error::InvalidCertificate(cert) => match cert {
            rustls::CertificateError::Expired | rustls::CertificateError::ExpiredContext { .. } => {
                ("CERT_HAS_EXPIRED", "certificate has expired")
            }
            rustls::CertificateError::NotValidForName | rustls::CertificateError::NotValidForNameContext { .. } => {
                ("ERR_TLS_CERT_ALTNAME_INVALID", "Hostname/IP does not match certificate's altnames")
            }
            rustls::CertificateError::UnknownIssuer => {
                ("UNABLE_TO_VERIFY_LEAF_SIGNATURE", "unable to verify the first certificate")
            }
            _ => return Some(HttpError::request(tls.to_string(), None)),
        },
        _ => return Some(HttpError::request(tls.to_string(), None)),
    };
    Some(HttpError::request(message, Some(code)))
}

/// The proxy of one request: a `CONNECT` tunnel through `url`.
#[derive(Debug, Clone)]
pub(in super::super) struct Proxy {
    pub url: url::Url,
    /// The user and password, already decoded (`hpagent` calls `decodeURIComponent`).
    pub auth: Option<(String, String)>,
}

impl Proxy {
    /// `credentials` replace the ones of the URL. `None` for a URL that upstream refuses.
    pub fn parse(url: &str, credentials: Option<&(String, String)>) -> Option<Self> {
        let shape = regex::Regex::new(r"(?i)^(https?://)?(.+)?:([0-9]+)?").expect("regex");
        let url = url::Url::parse(url).ok().filter(|_| shape.is_match(url))?;
        let decode = |s: &str| super::cookies::decode_uri_component(s).unwrap_or_else(|| s.to_owned());
        let (user, password) = match credentials {
            Some(credentials) => credentials.clone(),
            None => (decode(url.username()), decode(url.password().unwrap_or_default())),
        };
        let auth = (!user.is_empty() || !password.is_empty()).then_some((user, password));
        Some(Self { url, auth })
    }
}

/// How to reach the server of one request.
pub(super) struct Route<'a> {
    pub tls: Arc<rustls::ClientConfig>,
    /// `servername`: the SNI and the name the certificate must match.
    pub servername: Option<&'a str>,
    pub proxy: Option<&'a Proxy>,
    pub insecure_parser: bool,
    /// The idle connections of the node, when `persist` is on.
    pub pool: Option<&'a Pool>,
    /// The most bytes to read from the server, head and body.
    pub limit: Option<usize>,
}

/// A connection that gives an error after `left` bytes.
struct Limited {
    io: Box<dyn Io>,
    left: usize,
}

impl AsyncRead for Limited {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.io).poll_read(cx, buf))?;
        match self.left.checked_sub(buf.filled().len() - before) {
            Some(left) => self.left = left,
            None => return Poll::Ready(Err(std::io::Error::other("the response is too large"))),
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Limited {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

pub(super) struct Request<'a> {
    pub method: &'a str,
    pub url: &'a url::Url,
    /// Name and value, in order, with the case the user gave.
    pub headers: &'a [(String, String)],
    pub body: Option<&'a [u8]>,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

struct Conn {
    io: Box<dyn Io>,
    buf: Vec<u8>,
}

impl Conn {
    /// Whether the server sent nothing, not even the end of the stream, since the last response.
    fn is_idle(&mut self) -> bool {
        self.io.read(&mut [0; 1]).now_or_never().is_none()
    }
}

/// RFC 9110, 9.2.2.
fn is_idempotent(method: &str) -> bool {
    ["GET", "HEAD", "OPTIONS", "TRACE", "PUT", "DELETE"].iter().any(|m| method.eq_ignore_ascii_case(m))
}

/// The idle keep-alive connections of one node, by origin and proxy.
#[derive(Default)]
pub(super) struct Pool {
    idle: std::sync::Mutex<HashMap<String, Vec<Conn>>>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool").finish_non_exhaustive()
    }
}

impl Pool {
    fn take(&self, key: &str) -> Option<Conn> {
        self.idle.lock().ok()?.get_mut(key)?.pop()
    }

    fn put(&self, key: String, conn: Conn) {
        if let Ok(mut idle) = self.idle.lock() {
            idle.entry(key).or_default().push(conn);
        }
    }
}

fn host_of(url: &url::Url) -> Result<String, HttpError> {
    match url.host() {
        Some(url::Host::Domain(d)) => Ok(d.to_owned()),
        Some(url::Host::Ipv4(ip)) => Ok(ip.to_string()),
        Some(url::Host::Ipv6(ip)) => Ok(ip.to_string()),
        None => Err(HttpError::request(format!("Invalid URL: {url}"), Some("ERR_INVALID_URL"))),
    }
}

fn port_of(url: &url::Url) -> u16 {
    url.port_or_known_default().unwrap_or(80)
}

/// The `Host` header Node.js writes: the port only when it is not the default one.
fn host_header(url: &url::Url) -> String {
    let host = match url.host() {
        Some(url::Host::Ipv6(ip)) => format!("[{ip}]"),
        Some(host) => host.to_string(),
        None => String::new(),
    };
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

async fn tcp_connect(host: &str, port: u16) -> Result<TcpStream, HttpError> {
    let addrs: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| HttpError::request(format!("getaddrinfo ENOTFOUND {host}"), Some("ENOTFOUND")))?
        .collect();
    let mut last = None;
    for addr in &addrs {
        match TcpStream::connect(addr).await {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last = Some(HttpError::io(&err, "connect", &addr.to_string())),
        }
    }
    Err(last.unwrap_or_else(|| HttpError::request(format!("getaddrinfo ENOTFOUND {host}"), Some("ENOTFOUND"))))
}

async fn tls_connect(io: Box<dyn Io>, config: Arc<rustls::ClientConfig>, name: &str) -> Result<Box<dyn Io>, HttpError> {
    let server_name = rustls::pki_types::ServerName::try_from(name.to_owned())
        .map_err(|e| HttpError::request(format!("Invalid server name '{name}': {e}"), None))?;
    let stream = tokio_rustls::TlsConnector::from(config)
        .connect(server_name, io)
        .await
        .map_err(|err| HttpError::io(&err, "read", ""))?;
    Ok(Box::new(stream))
}

/// A new connection to the server of `url`, through the proxy when there is one.
/// A connection to the server of `url`, without its TLS: direct, or through the tunnel of `proxy`.
pub(in super::super) async fn open(url: &url::Url, proxy: Option<&Proxy>) -> Result<Box<dyn Io>, HttpError> {
    let (host, port) = (host_of(url)?, port_of(url));
    match proxy {
        None => Ok(Box::new(tcp_connect(&host, port).await?)),
        Some(proxy) => {
            let proxy_host = host_of(&proxy.url)?;
            let mut io: Box<dyn Io> = Box::new(tcp_connect(&proxy_host, port_of(&proxy.url)).await?);
            if proxy.url.scheme() == "https" {
                io = tls_connect(io, super::super::tls_client::default_client_config(), &proxy_host).await?;
            }
            let mut conn = Conn { io, buf: Vec::new() };
            let authority = match url.host() {
                Some(url::Host::Ipv6(ip)) => format!("[{ip}]:{port}"),
                _ => format!("{host}:{port}"),
            };
            // `hpagent`: the agent keeps the tunnel alive.
            let mut head = format!("CONNECT {authority} HTTP/1.1\r\nconnection: keep-alive\r\nhost: {authority}\r\n");
            if let Some((user, password)) = &proxy.auth {
                let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
                head.push_str(&format!("proxy-authorization: Basic {token}\r\n"));
            }
            head.push_str("\r\n");
            conn.io.write_all(head.as_bytes()).await.map_err(|e| HttpError::io(&e, "write", ""))?;
            let (status, _, _, _) = read_head(&mut conn, true).await?;
            if status != 200 {
                return Err(HttpError::request(format!("Bad response: {status}"), None));
            }
            Ok(conn.io)
        }
    }
}

async fn connect(url: &url::Url, route: &Route<'_>) -> Result<Conn, HttpError> {
    let mut conn = Conn { io: open(url, route.proxy).await?, buf: Vec::new() };
    if url.scheme() == "https" {
        let name = route.servername.map(str::to_owned).map_or_else(|| host_of(url), Ok)?;
        conn.io = tls_connect(conn.io, route.tls.clone(), &name).await?;
    }
    if let Some(left) = route.limit {
        conn.io = Box::new(Limited { io: conn.io, left });
    }
    Ok(conn)
}

fn pool_key(url: &url::Url, route: &Route<'_>) -> String {
    let proxy = route.proxy.map(|p| p.url.as_str()).unwrap_or_default();
    format!("{}://{}|{}|{}", url.scheme(), host_header(url), route.servername.unwrap_or_default(), proxy)
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

fn request_bytes(req: &Request<'_>, keep_alive: bool) -> Result<Vec<u8>, HttpError> {
    let mut target = req.url.path().to_owned();
    if let Some(query) = req.url.query() {
        target.push('?');
        target.push_str(query);
    }
    let mut out = format!("{} {target} HTTP/1.1\r\n", req.method);
    for (name, value) in req.headers {
        if name.is_empty() || name.bytes().any(|b| b <= b' ' || b == b':' || b >= 0x7f) {
            return Err(HttpError::request(
                format!("Header name must be a valid HTTP token [\"{name}\"]"),
                Some("ERR_INVALID_HTTP_TOKEN"),
            ));
        }
        if value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return Err(HttpError::request(
                format!("Invalid character in header content [\"{name}\"]"),
                Some("ERR_INVALID_CHAR"),
            ));
        }
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    // Node.js adds `Host` and `Connection` after the headers of the user.
    if !has_header(req.headers, "host") {
        out.push_str(&format!("Host: {}\r\n", host_header(req.url)));
    }
    if !has_header(req.headers, "connection") {
        out.push_str(if keep_alive { "Connection: keep-alive\r\n" } else { "Connection: close\r\n" });
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    if let Some(body) = req.body {
        bytes.extend_from_slice(body);
    }
    Ok(bytes)
}

/// Send one request and read its response. Redirects, cookies and authentication are the
/// caller's job, as they are got's job and not Node.js's.
pub(super) async fn send(req: &Request<'_>, route: &Route<'_>) -> Result<Response, HttpError> {
    let bytes = request_bytes(req, route.pool.is_some())?;
    let key = pool_key(req.url, route);
    if let Some(pool) = route.pool {
        while let Some(mut conn) = pool.take(&key) {
            // The server closed it meanwhile: use another one.
            if !conn.is_idle() {
                continue;
            }
            match exchange(&mut conn, req, &bytes, route).await {
                Ok(response) => return finish(conn, response, route, key),
                // The server can have processed the request: only an idempotent one goes out again.
                Err(err) if !is_idempotent(req.method) => return Err(err),
                Err(_) => {}
            }
        }
    }
    let mut conn = connect(req.url, route).await?;
    let response = exchange(&mut conn, req, &bytes, route).await?;
    finish(conn, response, route, key)
}

fn finish(
    conn: Conn,
    (response, reusable): (Response, bool),
    route: &Route<'_>,
    key: String,
) -> Result<Response, HttpError> {
    if let Some(pool) = route.pool
        && reusable
        && conn.buf.is_empty()
    {
        pool.put(key, conn);
    }
    Ok(response)
}

async fn exchange(
    conn: &mut Conn,
    req: &Request<'_>,
    bytes: &[u8],
    route: &Route<'_>,
) -> Result<(Response, bool), HttpError> {
    conn.io.write_all(bytes).await.map_err(|e| HttpError::io(&e, "write", ""))?;
    conn.io.flush().await.map_err(|e| HttpError::io(&e, "write", ""))?;
    let (status, minor, headers) = loop {
        let (status, minor, headers, _) = read_head(conn, route.insecure_parser).await?;
        // `100 Continue` and the other informational responses come before the real one.
        if (100..200).contains(&status) && status != 101 {
            continue;
        }
        break (status, minor, headers);
    };
    let value = |name: &str| headers.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    let connection = value("connection").unwrap_or_default().to_ascii_lowercase();
    let mut reusable = if minor == 0 { connection.contains("keep-alive") } else { !connection.contains("close") };
    let body = if req.method.eq_ignore_ascii_case("HEAD") || status == 204 || status == 304 || status < 200 {
        Vec::new()
    } else if value("transfer-encoding").is_some_and(|te| te.to_ascii_lowercase().trim_end().ends_with("chunked")) {
        read_chunked(conn, route.insecure_parser).await?
    } else if let Some(length) = content_length(&headers)? {
        read_exact(conn, length).await?
    } else {
        reusable = false;
        read_to_end(conn).await?
    };
    Ok((Response { status, headers, body }, reusable))
}

fn content_length(headers: &[(String, String)]) -> Result<Option<usize>, HttpError> {
    let mut length = None;
    for (_, value) in headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("content-length")) {
        let parsed: usize = value
            .trim()
            .parse()
            .map_err(|_| HttpError::parse("Invalid character in Content-Length", "HPE_INVALID_CONTENT_LENGTH"))?;
        if length.is_some_and(|l| l != parsed) {
            return Err(HttpError::parse("Duplicate Content-Length", "HPE_UNEXPECTED_CONTENT_LENGTH"));
        }
        length = Some(parsed);
    }
    Ok(length)
}

async fn fill(conn: &mut Conn) -> Result<usize, HttpError> {
    let mut chunk = [0u8; 8192];
    let n = conn.io.read(&mut chunk).await.map_err(|e| HttpError::io(&e, "read", ""))?;
    conn.buf.extend_from_slice(&chunk[..n]);
    Ok(n)
}

/// The end of the header block: the index after the first empty line.
fn head_end(buf: &[u8]) -> Option<usize> {
    let mut start = 0;
    while let Some(pos) = buf[start..].iter().position(|b| *b == b'\n') {
        let line = &buf[start..start + pos];
        if line.is_empty() || line == b"\r" {
            return Some(start + pos + 1);
        }
        start += pos + 1;
    }
    None
}

const MAX_HEAD: usize = 16 * 1024;

/// Read a status line and its headers: status, HTTP minor version, headers, head length.
async fn read_head(conn: &mut Conn, insecure: bool) -> Result<(u16, u8, Vec<(String, String)>, usize), HttpError> {
    let end = loop {
        if let Some(end) = head_end(&conn.buf) {
            break end;
        }
        if conn.buf.len() > MAX_HEAD {
            return Err(HttpError::parse("Header overflow", "HPE_HEADER_OVERFLOW"));
        }
        if fill(conn).await? == 0 {
            return Err(if conn.buf.is_empty() {
                HttpError::request("socket hang up", Some("ECONNRESET"))
            } else {
                HttpError::parse("Expected HTTP/", "HPE_INVALID_CONSTANT")
            });
        }
    };
    let head: Vec<u8> = conn.buf.drain(..end).collect();
    if !insecure {
        // llhttp in strict mode wants CRLF everywhere.
        let first_lf = head.iter().position(|b| *b == b'\n').unwrap_or(0);
        for (i, b) in head.iter().enumerate() {
            if *b == b'\n' && (i == 0 || head[i - 1] != b'\r') {
                let reason = if i == first_lf {
                    "Missing expected CR after response line"
                } else {
                    "Missing expected CR after header value"
                };
                return Err(HttpError::parse(reason, "HPE_CR_EXPECTED"));
            }
        }
    }
    let mut config = httparse::ParserConfig::default();
    if insecure {
        config
            .allow_spaces_after_header_name_in_responses(true)
            .allow_obsolete_multiline_headers_in_responses(true)
            .ignore_invalid_headers_in_responses(true);
    }
    let mut slots = vec![httparse::EMPTY_HEADER; 128];
    let mut response = httparse::Response::new(&mut slots);
    match config.parse_response(&mut response, &head) {
        Ok(httparse::Status::Complete(_)) => {}
        Ok(httparse::Status::Partial) => return Err(HttpError::parse("Expected HTTP/", "HPE_INVALID_CONSTANT")),
        Err(httparse::Error::TooManyHeaders) => return Err(HttpError::parse("Header overflow", "HPE_HEADER_OVERFLOW")),
        Err(httparse::Error::Status) => return Err(HttpError::parse("Invalid status code", "HPE_INVALID_STATUS")),
        Err(httparse::Error::Version) => return Err(HttpError::parse("Expected HTTP/", "HPE_INVALID_CONSTANT")),
        Err(_) => return Err(HttpError::parse("Invalid header token", "HPE_INVALID_HEADER_TOKEN")),
    }
    let status = response.code.unwrap_or(0);
    let minor = response.version.unwrap_or(1);
    let headers = response
        .headers
        .iter()
        .map(|h| (h.name.to_owned(), String::from_utf8_lossy(h.value).trim().to_owned()))
        .collect();
    Ok((status, minor, headers, end))
}

async fn read_exact(conn: &mut Conn, length: usize) -> Result<Vec<u8>, HttpError> {
    while conn.buf.len() < length {
        if fill(conn).await? == 0 {
            return Err(HttpError::request("aborted", Some("ECONNRESET")));
        }
    }
    Ok(conn.buf.drain(..length).collect())
}

async fn read_to_end(conn: &mut Conn) -> Result<Vec<u8>, HttpError> {
    while fill(conn).await? > 0 {}
    Ok(std::mem::take(&mut conn.buf))
}

async fn read_line(conn: &mut Conn, insecure: bool) -> Result<Vec<u8>, HttpError> {
    loop {
        if let Some(pos) = conn.buf.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = conn.buf.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            } else if !insecure {
                return Err(HttpError::parse("Missing expected CR after chunk size", "HPE_CR_EXPECTED"));
            }
            return Ok(line);
        }
        if conn.buf.len() > MAX_HEAD {
            return Err(HttpError::parse("Chunk size overflow", "HPE_INVALID_CHUNK_SIZE"));
        }
        if fill(conn).await? == 0 {
            return Err(HttpError::request("aborted", Some("ECONNRESET")));
        }
    }
}

async fn read_chunked(conn: &mut Conn, insecure: bool) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    loop {
        let line = read_line(conn, insecure).await?;
        let size_text = String::from_utf8_lossy(&line);
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| HttpError::parse("Invalid character in chunk size", "HPE_INVALID_CHUNK_SIZE"))?;
        if size == 0 {
            // Trailers, up to the empty line.
            while !read_line(conn, insecure).await?.is_empty() {}
            return Ok(body);
        }
        body.extend(read_exact(conn, size).await?);
        if !read_line(conn, insecure).await?.is_empty() {
            return Err(HttpError::parse("Expected LF after chunk data", "HPE_STRICT"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn parse(raw: &'static [u8], insecure: bool) -> Result<(u16, Vec<(String, String)>), HttpError> {
        let mut conn = Conn { io: Box::new(tokio::io::empty()), buf: raw.to_vec() };
        read_head(&mut conn, insecure).await.map(|(status, _, headers, _)| (status, headers))
    }

    #[tokio::test]
    async fn bare_lf_is_a_parse_error_unless_insecure() {
        let raw = b"HTTP/1.0 200\nContent-Type: text/plain\n\nHelloWorld";
        let err = parse(raw, false).await.unwrap_err();
        assert!(err.to_string().starts_with("RequestError: Parse Error"), "{err}");
        let (status, headers) = parse(raw, true).await.unwrap();
        assert_eq!(status, 200);
        assert_eq!(headers, vec![("Content-Type".to_owned(), "text/plain".to_owned())]);
    }

    #[test]
    fn header_names_keep_their_case() {
        let url = url::Url::parse("http://localhost:1880/a?b=c").unwrap();
        let headers = vec![("X-Test-HEAD".to_owned(), "foo".to_owned())];
        let req = Request { method: "GET", url: &url, headers: &headers, body: None };
        let text = String::from_utf8(request_bytes(&req, false).unwrap()).unwrap();
        assert_eq!(
            text,
            "GET /a?b=c HTTP/1.1\r\nX-Test-HEAD: foo\r\nHost: localhost:1880\r\nConnection: close\r\n\r\n"
        );
    }

    /// Send two requests to a server that answers the first one of each connection, then reads one more and closes.
    async fn send_twice(method: &'static str) -> Result<Response, HttpError> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
                let _ = stream.read(&mut request).await;
            }
        });
        let pool = Pool::default();
        let route = Route {
            tls: super::super::super::tls_client::default_client_config(),
            servername: None,
            proxy: None,
            insecure_parser: false,
            pool: Some(&pool),
            limit: None,
        };
        let req = Request { method, url: &url, headers: &[], body: None };
        send(&req, &route).await.unwrap();
        let second = send(&req, &route).await;
        server.abort();
        second
    }

    #[tokio::test]
    async fn a_post_is_not_sent_twice_when_the_connection_breaks() {
        assert_eq!(send_twice("POST").await.unwrap_err().code.as_deref(), Some("ECONNRESET"));
        assert_eq!(send_twice("GET").await.unwrap().status, 200);
    }

    #[tokio::test]
    async fn a_connection_the_server_closed_is_not_idle() {
        let (client, server) = tokio::io::duplex(8);
        let mut conn = Conn { io: Box::new(client), buf: Vec::new() };
        assert!(conn.is_idle());
        drop(server);
        assert!(!conn.is_idle());
    }

    #[tokio::test]
    async fn chunked_bodies_are_decoded() {
        let mut conn = Conn { io: Box::new(tokio::io::empty()), buf: b"5\r\nhello\r\n0\r\n\r\n".to_vec() };
        assert_eq!(read_chunked(&mut conn, false).await.unwrap(), b"hello");
    }
}
