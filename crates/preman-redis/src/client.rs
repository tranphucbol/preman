//! One connection to one server: TCP or TLS, the login, the database, then the command.

use std::fmt::Display;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use bytes::BytesMut;
use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;
use rustls::ProtocolVersion;
use rustls_pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::address::{Address, hide};
use crate::cluster;
use crate::probe::Tls;
use crate::reply::Reply;
use crate::resp::{Decoded, Decoder, encode};

/// The protocol asked for first. A server that does not know `HELLO` is spoken to in RESP2.
const NEWEST_PROTOCOL: u8 = 3;
pub(crate) const OLDEST_PROTOCOL: u8 = 2;
/// The user a password alone logs in as.
const DEFAULT_USER: &str = "default";
/// The error codes of a server that will not switch protocol, and still answers RESP2: it does not
/// know `HELLO`, does not know RESP3, or does not let this user call it.
const NO_HELLO: [&str; 3] = ["ERR", "NOPROTO", "NOPERM"];
const NO_LOGIN: &str = "NOAUTH";
/// The error codes that say the greeting's login, or its absence, is the trouble.
const LOGIN_CODES: [&str; 2] = [NO_LOGIN, "WRONGPASS"];
/// What to do about [`NO_LOGIN`].
const LOGIN_HINT: &str = "the server wants a login: write it in the connection url, redis://user:password@host, or redis://:password@host for a password alone";
/// How [`refused`] ends its message.
const REFUSED: &str = "refused the login";
/// How a server before Redis 6 refuses an `AUTH` that names a user.
const ONE_WORD_LOGIN: &str = "ERR wrong number of arguments";
const NO_USERS: &str = "the server has no users, which came with Redis 6: write the password alone in the connection url, redis://:password@host";
/// How a node of a Redis Cluster refuses a database other than 0.
const NO_DATABASES: &str = "ERR SELECT is not allowed in cluster mode";
const ONE_DATABASE: &str =
    "a Redis Cluster has database 0 only: leave the number out of the connection url";
const READ_CHUNK_BYTES: usize = 64 * 1024;
const REDIS: &str = "Redis";
const VALKEY: &str = "Valkey";

trait Transport: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Transport for T {}

pub(crate) struct Connection {
    stream: Box<dyn Transport>,
    input: BytesMut,
    decoder: Decoder,
    /// `Redis 7.4.1`, or `Redis` when the server did not say.
    pub server: String,
    /// 2 or 3.
    pub protocol: u8,
    /// `None` on a plain connection.
    pub tls: Option<Tls>,
    /// The address the host led to.
    pub peer: Option<SocketAddr>,
}

impl Connection {
    /// Connects to `address`, logs in and selects the database. Replies may take `budget` bytes.
    pub async fn open(
        address: &Address,
        certs: &TlsCertOptions,
        budget: usize,
    ) -> Result<Self, PremanError> {
        let tcp = TcpStream::connect((address.host.as_str(), address.port))
            .await
            .map_err(|error| unreachable(address, [error.to_string()]))?;
        // A command waits for its reply, so there is nothing to gather into one packet.
        let _ = tcp.set_nodelay(true);
        let peer = tcp.peer_addr().ok();
        let (stream, tls): (Box<dyn Transport>, _) = if address.tls {
            let (stream, tls) = secure(tcp, address, certs).await?;
            (Box::new(stream), Some(tls))
        } else {
            (Box::new(tcp), None)
        };
        let mut connection = Self {
            stream,
            input: BytesMut::new(),
            decoder: Decoder::new(budget),
            server: REDIS.to_owned(),
            protocol: OLDEST_PROTOCOL,
            tls,
            peer,
        };
        connection.greet(address).await?;
        if address.database != 0 {
            let number = address.database.to_string();
            if let Err(error) = connection.handshake(address, &["SELECT", &number]).await? {
                let mut details = Vec::new();
                // The advice goes first: a connection test shows one detail.
                if error.starts_with(NO_DATABASES) {
                    details.push(ONE_DATABASE.to_owned());
                }
                details.push(format!(
                    "selecting database {number}, which the connection url names"
                ));
                return Err(rejected(&masked(address, &error), details));
            }
        }
        Ok(connection)
    }

    /// Logs in and agrees on the protocol.
    async fn greet(&mut self, address: &Address) -> Result<(), PremanError> {
        let newest = NEWEST_PROTOCOL.to_string();
        let mut hello = vec!["HELLO", &newest];
        if let Some(password) = &address.password {
            let user = address.user.as_deref().unwrap_or(DEFAULT_USER);
            hello.extend(["AUTH", user, password]);
        }
        let error = match self.handshake(address, &hello).await? {
            Ok(greeting) => {
                self.protocol = NEWEST_PROTOCOL;
                self.server = greeted(&greeting);
                return Ok(());
            }
            Err(error) => error,
        };
        let code = code_of(&error);
        if LOGIN_CODES.contains(&code) {
            return Err(refused(address, &error));
        }
        if !NO_HELLO.contains(&code) {
            return Err(rejected(&masked(address, &error), Vec::new()));
        }
        let Some(password) = &address.password else {
            return Ok(());
        };
        let alone = ["AUTH", password];
        let answer = match &address.user {
            Some(user) => self.handshake(address, &["AUTH", user, password]).await?,
            None => self.handshake(address, &alone).await?,
        };
        let Err(mut error) = answer else {
            return Ok(());
        };
        if address.user.is_some() && error.starts_with(ONE_WORD_LOGIN) {
            if address.user.as_deref() != Some(DEFAULT_USER) {
                // The advice goes first: a connection test shows one detail.
                return Err(refused(address, &error)
                    .with_details([NO_USERS.to_owned(), masked(address, &error)]));
            }
            // A password alone is the default user's on every version, so this is the same login.
            // It is not sent first: a server whose default user needs no password refuses it.
            match self.handshake(address, &alone).await? {
                Ok(_) => return Ok(()),
                Err(refusal) => error = refusal,
            }
        }
        Err(refused(address, &error))
    }

    /// Tells a cluster node to take the next command for a slot that is still being moved to it.
    pub async fn ask(&mut self, address: &Address) -> Result<(), PremanError> {
        match self.handshake(address, &["ASKING"]).await? {
            Ok(_) => Ok(()),
            Err(error) => Err(rejected(
                &masked(address, &error),
                vec!["sending ASKING".to_owned()],
            )),
        }
    }

    /// Sends one command of the greeting; the error reply when it was refused.
    async fn handshake(
        &mut self,
        address: &Address,
        words: &[&str],
    ) -> Result<Result<Reply, String>, PremanError> {
        let arguments = words
            .iter()
            .map(|word| word.as_bytes().to_vec())
            .collect::<Vec<_>>();
        let answer = self.call(&arguments).await.map_err(|cause| {
            let mut details = vec![cause];
            if self.tls.is_none() {
                details.push(
                    "if the server expects TLS, write the connection url with rediss://".to_owned(),
                );
            }
            unreachable(address, details)
        })?;
        Ok(match answer.reply {
            Reply::Error(error) => Err(error),
            reply => Ok(reply),
        })
    }

    /// Sends one command and reads its reply. The error is why there is none.
    pub async fn call(&mut self, arguments: &[Vec<u8>]) -> Result<Decoded, String> {
        let sent = async {
            self.stream.write_all(&encode(arguments)).await?;
            self.stream.flush().await
        }
        .await;
        match (self.receive().await, sent) {
            (Ok(answer), _) => Ok(answer),
            // A server that hangs up on a command it will not take breaks the write; when it said
            // why, that was the answer above.
            (Err(_), Err(error)) => Err(error.to_string()),
            (Err(cause), Ok(())) => Err(cause),
        }
    }

    async fn receive(&mut self) -> Result<Decoded, String> {
        loop {
            match self.decoder.decode(&mut self.input) {
                Ok(Some(answer)) => return Ok(answer),
                Ok(None) => {}
                Err(error) => {
                    return Err(format!(
                        "the server's answer is not the Redis protocol: {}",
                        error.0
                    ));
                }
            }
            self.input.reserve(READ_CHUNK_BYTES);
            match self.stream.read_buf(&mut self.input).await {
                Ok(0) => return Err("the server closed the connection".to_owned()),
                Ok(_) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

async fn secure(
    tcp: TcpStream,
    address: &Address,
    certs: &TlsCertOptions,
) -> Result<(tokio_rustls::client::TlsStream<TcpStream>, Tls), PremanError> {
    let config = preman_tls::config::client_config(certs, &[]).map_err(|error| {
        PremanError::new("could not load the TLS material".to_owned()).with_details([error])
    })?;
    let name = ServerName::try_from(address.host.clone()).map_err(|_| {
        unreachable(
            address,
            [address.hide_host(&format!(
                "\"{}\" is not a name a certificate can carry",
                address.host
            ))],
        )
    })?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|error| {
            let details = tls_details(&error);
            unreachable(address, details.iter().map(|line| address.hide_host(line)))
        })?;
    let version = stream
        .get_ref()
        .1
        .protocol_version()
        .map(|version| match version {
            ProtocolVersion::TLSv1_3 => "TLS 1.3".to_owned(),
            ProtocolVersion::TLSv1_2 => "TLS 1.2".to_owned(),
            other => format!("{other:?}"),
        });
    let verified_host = (!certs.insecure).then(|| address.host.clone());
    Ok((
        stream,
        Tls {
            version,
            verified_host,
        },
    ))
}

fn tls_details(error: &io::Error) -> Vec<String> {
    let hints = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .map(preman_tls::config::failure_hints)
        .unwrap_or_default();
    let mut details = vec![error.to_string()];
    if hints.is_empty() {
        details
            .push("if the server does not use TLS, write the connection url with redis://".into());
    }
    details.extend(hints);
    details
}

/// The server as `HELLO` names it.
fn greeted(hello: &Reply) -> String {
    let text = |name: &str| hello.field(name).and_then(Reply::text);
    server_label(text("server").as_deref(), text("version").as_deref())
}

/// `Redis 7.4.1`, from what the server says of itself.
pub(crate) fn server_label(name: Option<&str>, version: Option<&str>) -> String {
    let name = match name {
        None => REDIS,
        Some(name) if name.eq_ignore_ascii_case(REDIS) => REDIS,
        Some(name) if name.eq_ignore_ascii_case(VALKEY) => VALKEY,
        Some(other) => other,
    };
    match version {
        Some(version) => format!("{name} {version}"),
        None => name.to_owned(),
    }
}

/// The word an error reply starts with: `WRONGTYPE`, `ERR`.
pub(crate) fn code_of(error: &str) -> &str {
    error.split_whitespace().next().unwrap_or_default()
}

/// The server could not be reached, or did not answer as a Redis server.
pub(crate) fn unreachable<D: Display>(
    address: &Address,
    details: impl IntoIterator<Item = D>,
) -> PremanError {
    PremanError::new(format!(
        "could not connect to {REDIS} at {}",
        address.authority()
    ))
    .with_exit_code(Exit::Transport)
    .with_details(details.into_iter().map(|detail| detail.to_string()))
}

/// A server's words without the url's password, which some repeat with the command they refuse.
/// What the words mean is read before this: a password can be a word of the error.
fn masked(address: &Address, error: &str) -> String {
    hide(error, address.password.as_deref().unwrap_or_default())
}

/// The server refused the login with `error`, its own words: exit 3, as any error reply.
pub(crate) fn refused(address: &Address, error: &str) -> PremanError {
    let mut details = vec![masked(address, error).trim().to_owned()];
    if code_of(error) == NO_LOGIN {
        details.push(LOGIN_HINT.to_owned());
    }
    PremanError::new(format!(
        "the {REDIS} server at {} {REFUSED}",
        address.authority()
    ))
    .with_exit_code(Exit::Business)
    .with_details(details)
}

/// Whether `error` is a login refused for its password, or for having none. Read from preman's own
/// words, because the server's may be masked.
pub fn blames_password(error: &PremanError) -> bool {
    error.exit_code == Exit::Business
        && error.message.ends_with(REFUSED)
        && error.details.first().is_none_or(|first| first != NO_USERS)
}

/// An error reply: exit 3, with the server's own words, and what preman knows about its code.
pub(crate) fn rejected(error: &str, mut details: Vec<String>) -> PremanError {
    let code = code_of(error);
    if code == NO_LOGIN {
        details.push(LOGIN_HINT.to_owned());
    } else if let Some(advice) = cluster::advice(error) {
        details.push(advice.to_owned());
    }
    PremanError::new(error.trim().to_owned())
        .with_exit_code(Exit::Business)
        .with_details(details)
}
