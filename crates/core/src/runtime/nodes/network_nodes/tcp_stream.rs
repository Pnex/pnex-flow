//! What the three TCP nodes share: the connection, with TLS when the node names a `tls-config`, and the
//! bytes of a payload.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::tls_client;
use super::tls_config::TlsOptions;
use crate::PnexFlowError;
use crate::runtime::flow::Flow;
use crate::runtime::model::*;

pub(super) trait Io: AsyncRead + AsyncWrite + Send + Unpin + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + std::fmt::Debug> Io for T {}

/// A TCP connection, plain or TLS.
pub(super) type TcpIo = Box<dyn Io>;

/// The TLS of a node. `Err` is a `tls` that cannot be used: the node then fails, never sends plain text.
#[derive(Debug)]
pub(super) struct TcpTls(Option<Result<Settings, String>>);

#[derive(Debug)]
struct Settings {
    options: TlsOptions,
    client: Arc<rustls::ClientConfig>,
}

impl TcpTls {
    /// `id`: the `tls` property of the node.
    pub(super) fn new(flow: &Flow, id: Option<&str>) -> Self {
        let settings = |id: &str| -> Result<Settings, String> {
            let node = id.parse::<ElementId>().ok().and_then(|id| flow.engine()?.find_global_node_by_id(&id));
            let options = node.and_then(|node| super::tls_config::tls_options(node.as_ref()));
            let options = options.ok_or_else(|| format!("node {id} is not a tls-config node"))?;
            let client = tls_client::client_config(&options).map_err(|e| e.to_string())?;
            Ok(Settings { options, client })
        };
        Self(id.filter(|id| !id.is_empty()).map(settings))
    }

    fn settings(&self) -> crate::Result<Option<&Settings>> {
        match &self.0 {
            None => Ok(None),
            Some(Ok(settings)) => Ok(Some(settings)),
            Some(Err(e)) => Err(PnexFlowError::InvalidOperation(format!("TLS configuration: {e}")).into()),
        }
    }

    pub(super) async fn connect(
        &self,
        host: &str,
        port: u16,
        cancel: &CancellationToken,
    ) -> crate::Result<(TcpIo, SocketAddr)> {
        tokio::select! {
            _ = cancel.cancelled() => Err(PnexFlowError::TaskCancelled.into()),
            result = self.open(host, port) => result,
        }
    }

    async fn open(&self, host: &str, port: u16) -> crate::Result<(TcpIo, SocketAddr)> {
        let settings = self.settings()?;
        // The brackets of an IPv6 address are for a URL.
        let host = host.trim_matches(['[', ']']);
        let stream = TcpStream::connect((host, port)).await?;
        let peer = stream.peer_addr()?;
        keep_alive(&stream);
        let Some(settings) = settings else { return Ok((Box::new(stream), peer)) };
        let name = settings.options.servername.as_deref().filter(|name| !name.is_empty()).unwrap_or(host);
        let name = rustls::pki_types::ServerName::try_from(name.to_owned())?;
        let stream = tokio_rustls::TlsConnector::from(settings.client.clone()).connect(name, stream).await?;
        Ok((Box::new(stream), peer))
    }

    /// Listen on `host`, or on all the interfaces.
    pub(super) async fn listen(&self, host: Option<&str>, port: u16) -> crate::Result<TcpServer> {
        let acceptor = match self.settings()? {
            Some(settings) => Some(tls_client::server_config(&settings.options)?.into()),
            None => None,
        };
        let host = host.filter(|host| !host.is_empty()).unwrap_or("0.0.0.0").trim_matches(['[', ']']);
        Ok(TcpServer { listener: TcpListener::bind((host, port)).await?, acceptor })
    }
}

pub(super) struct TcpServer {
    pub(super) listener: TcpListener,
    acceptor: Option<tokio_rustls::TlsAcceptor>,
}

impl TcpServer {
    pub(super) async fn accept(&self) -> Incoming {
        loop {
            match self.listener.accept().await {
                Ok((stream, peer)) => {
                    keep_alive(&stream);
                    return Incoming { peer, stream, acceptor: self.acceptor.clone() };
                }
                Err(e) => {
                    // As a client that is already gone, or no file descriptor left: the listener stays.
                    log::error!("TCP: Failed to accept connection: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
}

pub(super) struct Incoming {
    pub(super) peer: SocketAddr,
    stream: TcpStream,
    acceptor: Option<tokio_rustls::TlsAcceptor>,
}

impl Incoming {
    /// For the task of the connection: a slow client does not block the next one.
    pub(super) async fn handshake(self) -> std::io::Result<TcpIo> {
        Ok(match self.acceptor {
            Some(acceptor) => Box::new(acceptor.accept(self.stream).await?),
            None => Box::new(self.stream),
        })
    }
}

/// Upstream: `setKeepAlive(true, 120000)`.
fn keep_alive(stream: &TcpStream) {
    let keep_alive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(120));
    if let Err(e) = socket2::SockRef::from(stream).set_tcp_keepalive(&keep_alive) {
        log::warn!("TCP: Failed to set the keep-alive: {e}");
    }
}

/// The bytes to send: a buffer as it is, any other value as its JavaScript text.
pub(super) fn payload_bytes(payload: &Variant) -> crate::Result<Vec<u8>> {
    match payload {
        Variant::Bytes(bytes) => Ok(bytes.clone()),
        // The TCP nodes give a buffer as an array of numbers.
        Variant::Array(items) => items
            .iter()
            .map(|item| item.as_number().and_then(|n| n.as_u64()).and_then(|n| u8::try_from(n).ok()))
            .collect::<Option<_>>()
            .ok_or_else(|| PnexFlowError::InvalidOperation("The array is not a list of bytes".to_owned()).into()),
        other => Ok(crate::text::js::js_string(other).into_owned().into_bytes()),
    }
}

/// What the tests of the TCP nodes share.
#[cfg(test)]
pub(super) mod test_tls {
    use super::*;
    use serde_json::json;

    pub(in super::super) const CERT: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../3rd-party/node-red/test/resources/ssl/server.crt");
    const KEY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../3rd-party/node-red/test/resources/ssl/server.key");

    /// A `tls-config` node with the id 9, for the two ends: its certificate is also its CA.
    pub(in super::super) fn node() -> serde_json::Value {
        json!({"id": "9", "type": "tls-config", "cert": CERT, "key": KEY, "ca": CERT, "servername": "localhost",
               "verifyservercert": true})
    }

    fn options() -> TlsOptions {
        let read = |path| Some(std::fs::read(path).unwrap());
        TlsOptions { cert: read(CERT), key: read(KEY), ca: read(CERT), ..Default::default() }
    }

    pub(in super::super) fn acceptor() -> tokio_rustls::TlsAcceptor {
        tls_client::server_config(&options()).unwrap().into()
    }

    pub(in super::super) async fn connect(port: u16) -> TcpIo {
        let options = TlsOptions { servername: Some("localhost".to_owned()), ..options() };
        let client = tls_client::client_config(&options).unwrap();
        let tls = TcpTls(Some(Ok(Settings { options, client })));
        tls.connect("127.0.0.1", port, &CancellationToken::new()).await.unwrap().0
    }

    /// A free port. The node under test takes it at once.
    pub(in super::super) async fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_is_sent_as_node_red_does() {
        let bytes = |value| payload_bytes(&value).unwrap();
        assert_eq!(bytes(Variant::Bytes(vec![0, 255])), [0, 255]);
        assert_eq!(bytes(Variant::from(serde_json::json!([1, 2]))), [1, 2]);
        assert_eq!(bytes(Variant::from(serde_json::json!(42))), b"42");
        assert_eq!(bytes(Variant::Bool(true)), b"true");
        assert!(payload_bytes(&Variant::from(serde_json::json!([256]))).is_err());
    }

    #[test]
    fn a_tls_server_needs_a_certificate() {
        assert!(tls_client::server_config(&TlsOptions::default()).is_err());
    }
}
