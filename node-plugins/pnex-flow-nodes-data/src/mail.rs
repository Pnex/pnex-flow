//! `smtp-server`, `mail out`, `imap-server` and `mail in`.

use std::collections::HashSet;
use std::fmt::Debug;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use async_imap::Session;
use async_imap::types::{Capability, Flag, UnsolicitedResponse};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, Mailboxes, MessageBuilder, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, CertificateStore, Identity, Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use mail_parser::{MessageParser, MessagePart};
use pnex_flow_core::Result;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::nodes::network_nodes::tls_client_config;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_util::sync::CancellationToken;

use crate::common::*;

/// The longest time for one answer of the IMAP server, and for one mail.
const IMAP_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq)]
enum Security {
    Tls,
    StartTls,
    None,
}

/// The address, the login and the protection of a mail server.
struct MailServer {
    server: Server,
    security: Security,
}

impl MailServer {
    /// `ports`: with TLS, then with STARTTLS or without protection.
    fn parse(engine: &Engine, config: &RedGlobalNodeConfig, ports: (u16, u16)) -> Result<Self> {
        let mut rest = config.rest.clone();
        let security = match choice(&rest, "security", &["tls", "starttls", "none"])? {
            "starttls" => Security::StartTls,
            "none" => Security::None,
            _ => Security::Tls,
        };
        if let Some(rest) = rest.as_object_mut() {
            rest.insert("usetls".to_owned(), (security != Security::None).into());
        }
        let port = if security == Security::Tls { ports.0 } else { ports.1 };
        Ok(Self { server: Server::parse(engine.downgrade(), &rest, port)?, security })
    }
}

#[global_node("smtp-server", red_name = "mail", module = "pnex-flow-nodes-data")]
pub struct SmtpServerNode {
    base: BaseGlobalNodeState,
    mail: MailServer,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "smtp-server",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl SmtpServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let mail = MailServer::parse(engine, config, (465, 587))?;
        Ok(Box::new(Self { base: global_state(engine, config, "smtp-server"), mail }))
    }

    fn transport(&self) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
        let server = &self.mail.server;
        let mut transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&server.host)
            .port(server.port)
            .timeout(Some(CONNECT_TIMEOUT));
        if let Some(tls) = server.pem_tls()? {
            let mut parameters = TlsParameters::builder(tls.servername.unwrap_or(server.host.clone()))
                .dangerous_accept_invalid_certs(tls.reject_unauthorized == Some(false))
                .certificate_store(if tls.ca.is_some() {
                    CertificateStore::None
                } else {
                    CertificateStore::WebpkiRoots
                });
            if let Some(ca) = tls.ca {
                for certificate in certificates(&ca)? {
                    parameters = parameters.add_root_certificate(certificate);
                }
            }
            if let (Some(cert), Some(key)) = (tls.cert, tls.key) {
                parameters = parameters.identify_with(Identity::from_pem(&cert, &key)?);
            }
            let parameters = parameters.build_rustls()?;
            // `Required`: without STARTTLS on the server, the node fails. It never sends in clear.
            transport = transport.tls(match self.mail.security {
                Security::StartTls => Tls::Required(parameters),
                _ => Tls::Wrapper(parameters),
            });
        }
        if let Some(user) = &server.user {
            transport =
                transport.credentials(Credentials::new(user.clone(), server.password.clone().unwrap_or_default()));
        }
        Ok(transport.build())
    }
}

/// `Certificate::from_pem` reads one certificate, and a CA file can hold more.
fn certificates(pem: &[u8]) -> Result<Vec<Certificate>> {
    use tokio_rustls::rustls::pki_types::CertificateDer;
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    CertificateDer::pem_slice_iter(pem)
        .map(|der| Ok(Certificate::from_der(der.map_err(|error| invalid(format!("CA: {error}")))?.to_vec())?))
        .collect()
}

#[async_trait]
impl GlobalNodeBehavior for SmtpServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

#[flow_node("mail out", red_name = "mail", module = "pnex-flow-nodes-data")]
struct MailOutNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    from: String,
    to: String,
    limit: Limit,
}

impl MailOutNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let (from, to) = (text(rest, "from"), text(rest, "to"));
        if !from.is_empty() {
            from.parse::<Mailbox>().map_err(|error| invalid(format!("mail out: from: {error}")))?;
        }
        to.parse::<Mailboxes>().map_err(|error| invalid(format!("mail out: to: {error}")))?;
        Ok(Box::new(Self {
            base,
            server: config_node::<SmtpServerNode>(flow, rest, "server")?,
            from,
            to,
            limit: Limit::parse(rest)?,
        }))
    }

    /// The addresses of the node have priority over those of the message.
    fn mail(&self, msg: &Msg) -> Result<Message> {
        let mut from = addresses(msg, "from", &self.from)?.into_iter();
        let (Some(from), None) = (from.next(), from.next()) else {
            return Err(invalid("a mail needs one sender: `from` in the node or msg.from"));
        };
        let id = format!("<{}@{}>", uuid(), from.email.domain());
        let mut mail = Message::builder().from(from).date_now().message_id(Some(id));
        type Add = fn(MessageBuilder, Mailbox) -> MessageBuilder;
        let lists: [(&str, &str, Add); 4] = [
            ("to", &self.to, MessageBuilder::to),
            ("cc", "", MessageBuilder::cc),
            ("bcc", "", MessageBuilder::bcc),
            ("replyTo", "", MessageBuilder::reply_to),
        ];
        for (name, configured, add) in lists {
            for address in addresses(msg, name, configured)? {
                mail = add(mail, address);
            }
        }
        if let Some(subject) = string(msg, "topic")? {
            if subject.contains(['\r', '\n']) {
                return Err(invalid("the subject has more than one line"));
            }
            mail = mail.subject(subject);
        }
        let plain = match msg.get("payload") {
            None | Some(Variant::Null) => None,
            Some(Variant::Bytes(_)) => return Err(invalid("a Buffer goes in msg.attachments, not in msg.payload")),
            Some(Variant::Object(_) | Variant::Array(_)) => Some(serde_json::to_string(msg.get("payload").unwrap())?),
            Some(value) => Some(value.to_string()?),
        };
        let body = match (plain, string(msg, "html")?) {
            (Some(plain), Some(html)) => MultiPart::alternative_plain_html(plain, html),
            (plain, Some(html)) if plain.is_none() => MultiPart::mixed().singlepart(SinglePart::html(html)),
            (plain, _) => MultiPart::mixed().singlepart(SinglePart::plain(plain.unwrap_or_default())),
        };
        let attachments = match msg.get("attachments") {
            None | Some(Variant::Null) => Vec::new(),
            Some(Variant::Array(items)) => items.iter().map(attachment).collect::<Result<_>>()?,
            Some(_) => return Err(invalid("msg.attachments must be an array")),
        };
        if attachments.is_empty() {
            return Ok(mail.multipart(body)?);
        }
        let mixed = MultiPart::mixed().multipart(body);
        Ok(mail.multipart(attachments.into_iter().fold(mixed, MultiPart::singlepart))?)
    }
}

fn uuid() -> String {
    Msg::generate_id().to_string()
}

fn string(msg: &Msg, name: &str) -> Result<Option<String>> {
    match msg.get(name) {
        None | Some(Variant::Null) => Ok(None),
        Some(Variant::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(invalid(format!("msg.{name} must be a string"))),
    }
}

/// The addresses of the node, else those of the message: a text with commas, or an array.
fn addresses(msg: &Msg, name: &str, configured: &str) -> Result<Mailboxes> {
    let text = match msg.get(name) {
        _ if !configured.is_empty() => configured.to_owned(),
        None | Some(Variant::Null) => return Ok(Mailboxes::new()),
        Some(Variant::String(value)) => value.clone(),
        Some(Variant::Array(items)) => items
            .iter()
            .map(|item| item.as_str().ok_or_else(|| invalid(format!("msg.{name} must hold strings"))))
            .collect::<Result<Vec<_>>>()?
            .join(","),
        Some(_) => return Err(invalid(format!("msg.{name} must be a string or an array"))),
    };
    if text.trim().is_empty() {
        return Ok(Mailboxes::new());
    }
    text.parse().map_err(|error| invalid(format!("msg.{name}: {error}")))
}

fn attachment(item: &Variant) -> Result<SinglePart> {
    let item = item.as_object().ok_or_else(|| invalid("an attachment must be an object"))?;
    let field = |name: &str| item.get(name).and_then(Variant::as_str).filter(|value| !value.is_empty());
    let name = field("filename").ok_or_else(|| invalid("an attachment needs a `filename`"))?;
    let content = match item.get("content") {
        Some(Variant::Bytes(data)) => data.clone(),
        Some(Variant::String(text)) => text.clone().into_bytes(),
        _ => return Err(invalid(format!("the attachment '{name}' needs a `content`: a Buffer or a string"))),
    };
    let kind = field("contentType").unwrap_or("application/octet-stream");
    let kind = ContentType::parse(kind).map_err(|error| invalid(format!("contentType '{kind}': {error}")))?;
    Ok(Attachment::new(name.to_owned()).body(content, kind))
}

impl Operate for MailOutNode {
    type Conn = AsyncSmtpTransport<Tokio1Executor>;
    /// The node opens a connection for each mail. This check opens one too, so it is rare.
    const IDLE_CHECK: Duration = Duration::from_secs(300);

    async fn connect(&self) -> Result<Self::Conn> {
        let mut transport =
            self.server.as_any().downcast_ref::<SmtpServerNode>().expect("checked by config_node").transport()?;
        self.check(&mut transport).await?;
        Ok(transport)
    }

    async fn check(&self, transport: &mut Self::Conn) -> Result<()> {
        if transport.test_connection().await? { Ok(()) } else { Err(invalid("the SMTP server is not ready")) }
    }

    async fn operate(&self, transport: &mut Self::Conn, msg: &MsgHandle, _: &CancellationToken) -> Result<()> {
        let mail = self.mail(&*msg.read().await)?;
        self.limit.wait(transport.send(mail)).await?;
        Ok(())
    }
}

#[async_trait]
impl FlowNodeBehavior for MailOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        operate_forever(self.as_ref(), &stop).await;
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send + Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Debug> Stream for T {}
type Imap = Session<Box<dyn Stream>>;

#[global_node("imap-server", red_name = "mail", module = "pnex-flow-nodes-data")]
pub struct ImapServerNode {
    base: BaseGlobalNodeState,
    mail: MailServer,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "imap-server",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl ImapServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let mail = MailServer::parse(engine, config, (993, 143))?;
        if mail.server.user.is_none() || mail.server.password.is_none() {
            return Err(invalid("imap-server: the user name or the password is missing"));
        }
        Ok(Box::new(Self { base: global_state(engine, config, "imap-server"), mail }))
    }

    async fn connect(&self) -> Result<Imap> {
        let server = &self.mail.server;
        let tcp = TcpStream::connect((server.host.as_str(), server.port)).await?;
        let tls = match server.tls()? {
            None => None,
            Some(options) => {
                let name = ServerName::try_from(options.servername.clone().unwrap_or(server.host.clone()))?;
                Some((TlsConnector::from(tls_client_config(&options)?), name))
            }
        };
        let greeted = |answer: Option<_>| answer.ok_or_else(|| invalid("the IMAP server closed the connection"));
        let client = match (tls, self.mail.security) {
            (Some((connector, name)), Security::StartTls) => {
                let mut client = async_imap::Client::new(tcp);
                greeted(client.read_response().await?)?;
                client.run_command_and_check_ok("STARTTLS", None).await?;
                // `into_inner` drops what came in clear before TLS: nothing of it can reach the session.
                let stream = connector.connect(name, client.into_inner()).await?;
                async_imap::Client::new(Box::new(stream) as Box<dyn Stream>)
            }
            (tls, _) => {
                let stream: Box<dyn Stream> = match tls {
                    Some((connector, name)) => Box::new(connector.connect(name, tcp).await?),
                    None => Box::new(tcp),
                };
                let mut client = async_imap::Client::new(stream);
                greeted(client.read_response().await?)?;
                client
            }
        };
        let (user, password) = (server.user.as_deref(), server.password.as_deref());
        let login = client.login(user.unwrap_or_default(), password.unwrap_or_default()).await;
        login.map_err(|(error, _)| invalid(format!("login: {error}")))
    }
}

#[async_trait]
impl GlobalNodeBehavior for ImapServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

#[flow_node("mail in", red_name = "mail", module = "pnex-flow-nodes-data")]
struct MailInNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    mailbox: String,
    interval: Duration,
    max_size: u32,
    progress: Mutex<Progress>,
}

/// What the server does not know yet. It is valid for one `UIDVALIDITY`.
#[derive(Default)]
struct Progress {
    validity: Option<u32>,
    /// The flow took this mail, but the server did not confirm that it is read.
    unconfirmed: Option<u32>,
    /// Mails that the node cannot give. They stay unread.
    refused: HashSet<u32>,
}

impl MailInNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let max_size = number(rest, "maxsize", 25, 1)?.checked_mul(1024 * 1024);
        Ok(Box::new(Self {
            base,
            server: config_node::<ImapServerNode>(flow, rest, "server")?,
            mailbox: Some(text(rest, "mailbox")).filter(|name| !name.is_empty()).unwrap_or("INBOX".to_owned()),
            // A server can close an IDLE after 30 min (RFC 2177).
            interval: Some(number(rest, "interval", 60, 1)?)
                .filter(|seconds| *seconds <= 29 * 60)
                .map(Duration::from_secs)
                .ok_or_else(|| invalid("interval is longer than 29 min"))?,
            max_size: max_size.and_then(|size| size.try_into().ok()).ok_or_else(|| invalid("maxsize is too large"))?,
            progress: Mutex::default(),
        }))
    }

    async fn consume(&self, stop: &CancellationToken) -> Result<()> {
        let open = async {
            let server = self.server.as_any().downcast_ref::<ImapServerNode>().expect("checked by config_node");
            let mut imap = server.connect().await?;
            let idle = imap.capabilities().await?.has(&Capability::Atom("IDLE".to_owned()));
            let mailbox = imap.select(&self.mailbox).await?;
            Ok::<_, anyhow::Error>((imap, idle, mailbox.uid_validity))
        };
        let (mut imap, idle, validity) = tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            opened = tokio::time::timeout(CONNECT_TIMEOUT, open) => {
                opened.map_err(|_| invalid("no connection to the server"))??
            }
        };
        show(self, Link::Connected, stop).await;
        let mut progress = self.progress.lock().await;
        if progress.validity != validity {
            *progress = Progress { validity, ..Default::default() };
        }
        while !stop.is_cancelled() {
            if self.read_new(&mut imap, &mut progress, stop).await? {
                continue;
            }
            if !idle {
                tokio::select! {
                    _ = stop.cancelled() => {}
                    _ = tokio::time::sleep(self.interval) => {}
                }
                continue;
            }
            let mut handle = imap.idle();
            limited(handle.init()).await?;
            {
                let (wait, _interrupt) = handle.wait_with_timeout(self.interval);
                tokio::select! {
                    _ = stop.cancelled() => {}
                    result = wait => drop(result?),
                }
            }
            imap = limited(handle.done()).await?;
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), imap.logout()).await;
        Ok(())
    }

    /// Give each unread mail to the flow, then mark it as read. `true`: other mails came meanwhile.
    async fn read_new(&self, imap: &mut Imap, progress: &mut Progress, stop: &CancellationToken) -> Result<bool> {
        while imap.unsolicited_responses.try_recv().is_ok() {}
        if let Some(uid) = progress.unconfirmed {
            mark_as_read(imap, uid).await?;
            progress.unconfirmed = None;
        }
        let mut unread: Vec<u32> = limited(imap.uid_search("UNSEEN")).await?.into_iter().collect();
        unread.sort_unstable();
        let mut news = false;
        while let Ok(response) = imap.unsolicited_responses.try_recv() {
            news |= matches!(response, UnsolicitedResponse::Exists(_));
        }
        progress.refused.retain(|uid| unread.contains(uid));
        unread.retain(|uid| !progress.refused.contains(uid));
        for uid in unread {
            if stop.is_cancelled() {
                return Ok(false);
            }
            // Another client can remove the mail after the search: then there is nothing to give.
            let Some(size) = fetch(imap, uid, "(UID RFC822.SIZE)").await?.and_then(|mail| mail.size) else { continue };
            let msg = if size > self.max_size {
                Err(invalid(format!("the mail {uid} has {size} bytes, more than `maxsize`: it stays unread")))
            } else {
                // `PEEK`: the server must not mark the mail as read before the flow took it.
                let Some(mail) = fetch(imap, uid, "(UID BODY.PEEK[])").await? else { continue };
                let msg = mail.body().and_then(|body| message(body, uid));
                msg.ok_or_else(|| invalid(format!("the mail {uid} is not readable: it stays unread")))
            };
            match msg {
                Ok(msg) => {
                    if let Err(error) = send_one(self, Envelope { port: 0, msg: MsgHandle::new(msg) }, stop).await {
                        // The flow did not take the mail: it stays unread, and it comes again.
                        return if stop.is_cancelled() { Ok(false) } else { Err(error) };
                    }
                    progress.unconfirmed = Some(uid);
                    mark_as_read(imap, uid).await?;
                    progress.unconfirmed = None;
                }
                Err(error) => {
                    self.report_error_text(error.to_string(), stop.clone()).await;
                    progress.refused.insert(uid);
                }
            }
        }
        Ok(news)
    }
}

#[async_trait]
impl FlowNodeBehavior for MailInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        tokio::select! {
            _ = consume_forever(self.as_ref(), &stop, || self.consume(&stop)) => {}
            // A server that does not answer must not hold the stop. A mail without its mark comes again.
            _ = async { stop.cancelled().await; tokio::time::sleep(DRAIN_TIMEOUT).await } => {}
        }
    }
}

async fn limited<T>(answer: impl Future<Output = async_imap::error::Result<T>>) -> Result<T> {
    Ok(tokio::time::timeout(IMAP_LIMIT, answer).await.map_err(|_| invalid("no answer of the IMAP server"))??)
}

async fn fetch(imap: &mut Imap, uid: u32, items: &str) -> Result<Option<async_imap::types::Fetch>> {
    let answers = async { imap.uid_fetch(uid.to_string(), items).await?.try_collect::<Vec<_>>().await };
    Ok(limited(answers).await?.into_iter().find(|mail| mail.uid == Some(uid)))
}

async fn mark_as_read(imap: &mut Imap, uid: u32) -> Result<()> {
    let answers = async { imap.uid_store(uid.to_string(), "+FLAGS (\\Seen)").await?.try_collect::<Vec<_>>().await };
    let answers = limited(answers).await?;
    // No answer: the mail is gone, or it was read already.
    if answers.iter().any(|mail| mail.flags().any(|flag| flag == Flag::Seen)) {
        return Ok(());
    }
    match fetch(imap, uid, "(UID FLAGS)").await? {
        Some(mail) if !mail.flags().any(|flag| flag == Flag::Seen) => {
            Err(invalid("the server does not mark the mail as read: is the mailbox read-only?"))
        }
        _ => Ok(()),
    }
}

fn message(raw: &[u8], uid: u32) -> Option<Msg> {
    let mail = MessageParser::new().parse(raw)?;
    let text = |value: Option<&str>| value.map_or(Variant::Null, Variant::from);
    let addresses = |list: Option<mail_parser::AddressList<'_>>| {
        let items = list.into_iter().flat_map(|list| {
            list.mailboxes()
                .map(|mailbox| Variant::from([("name", text(mailbox.name())), ("address", text(mailbox.address()))]))
                .collect::<Vec<_>>()
        });
        Variant::Array(items.collect())
    };
    let mut msg = Msg::default();
    let mut set = |name: &str, value: Variant| msg.set(name.to_owned(), value);
    set("topic", Variant::from(mail.subject().unwrap_or_default()));
    set("payload", Variant::String(mail.body_text(0).unwrap_or_default().into_owned()));
    if let Some(html) = mail.html_body().next().filter(|part| part.is_content_type("text", "html")) {
        set("html", html.text().map_or(Variant::Null, |html| Variant::String(html.into_owned())));
    }
    set("from", addresses(mail.from()));
    set("to", addresses(mail.to()));
    set("cc", addresses(mail.cc()));
    if let Some(date) = mail.date() {
        let seconds = date.to_timestamp();
        let offset = Duration::from_secs(seconds.unsigned_abs());
        let date = if seconds < 0 { UNIX_EPOCH.checked_sub(offset) } else { UNIX_EPOCH.checked_add(offset) };
        set("date", date.map_or(Variant::Null, Variant::Date));
    }
    set("messageId", text(mail.message_id()));
    set("uid", Variant::from(uid));
    set("attachments", Variant::Array(mail.attachments().map(|part| attached(&part)).collect()));
    Some(msg)
}

fn attached(part: &MessagePart<'_>) -> Variant {
    let kind = part.content_type().map_or("application/octet-stream".to_owned(), |kind| {
        format!("{}/{}", kind.ctype(), kind.subtype().unwrap_or("octet-stream"))
    });
    Variant::from([
        ("filename", part.attachment_name().map_or(Variant::Null, Variant::from)),
        ("contentType", Variant::String(kind)),
        ("contentId", part.content_id().map_or(Variant::Null, Variant::from)),
        ("content", Variant::Bytes(part.decoded().into_owned())),
    ])
}
