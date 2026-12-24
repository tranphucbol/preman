use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Mutex};

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::FakeRedisOptions;

const VERSION: &str = "7.4.1";
const OLD_VERSION: &str = "5.0.14";
const DEFAULT_USER: &str = "default";
const DATABASES: i64 = 16;
const RESP2: u8 = 2;
const RESP3: u8 = 3;
const WRONG_TYPE: &str = "WRONGTYPE Operation against a key holding the wrong kind of value";
const NOT_AN_INTEGER: &str = "ERR value is not an integer or out of range";
const NO_LOGIN: &str = "NOAUTH Authentication required.";
const WRONG_LOGIN: &str = "WRONGPASS invalid username-password pair or user is disabled.";
const NO_PASSWORD: &str = "ERR AUTH <password> called without any password configured for the default user. Are you sure your configuration is correct?";
const OLD_WRONG_LOGIN: &str = "ERR invalid password";
const OLD_NO_PASSWORD: &str = "ERR Client sent AUTH, but no password is set";
/// How much of an unknown command's arguments a server before Redis 7 repeats.
const REPEATED_BYTES: usize = 128;

type Bytes = Vec<u8>;

enum Entry {
    Text(Bytes),
    List(Vec<Bytes>),
    Set(BTreeSet<Bytes>),
    Hash(BTreeMap<Bytes, Bytes>),
    /// Each entry's id, and its fields and values in one flat list.
    Stream(Vec<(Bytes, Vec<Bytes>)>),
}

pub(crate) struct State {
    pub options: FakeRedisOptions,
    /// Commands answered with these bytes unless `ASKING` came right before.
    pub importing: Vec<(String, Bytes)>,
    keys: BTreeMap<Bytes, Entry>,
    pub received: Vec<String>,
}

impl State {
    pub fn new(options: FakeRedisOptions) -> Self {
        Self {
            options,
            importing: Vec::new(),
            keys: BTreeMap::new(),
            received: Vec::new(),
        }
    }
}

/// What one connection has set up.
struct Session {
    protocol: u8,
    logged_in: bool,
    /// The commands after `MULTI`, until `EXEC`.
    queue: Option<Vec<Vec<Bytes>>>,
    /// `ASKING` was the last command.
    asked: bool,
}

enum Out {
    Status(&'static str),
    Error(String),
    Integer(i64),
    Text(Bytes),
    Nothing,
    List(Vec<Out>),
    Set(Vec<Out>),
    Map(Vec<(Out, Out)>),
    /// Bytes a test wrote itself.
    Raw(Bytes),
}

impl Out {
    fn text(text: impl AsRef<[u8]>) -> Self {
        Self::Text(text.as_ref().to_vec())
    }

    /// An error is one line, so Redis writes the line breaks of what it repeats as spaces.
    fn error(text: impl Into<String>) -> Self {
        Self::Error(text.into().replace(['\r', '\n'], " "))
    }

    fn write(&self, protocol: u8, into: &mut Bytes) {
        let mut line = |kind: char, rest: &str| {
            into.extend_from_slice(format!("{kind}{rest}\r\n").as_bytes());
        };
        match self {
            Self::Status(text) => line('+', text),
            Self::Error(text) => line('-', text),
            Self::Integer(number) => line(':', &number.to_string()),
            Self::Nothing if protocol == RESP3 => line('_', ""),
            Self::Nothing => line('$', "-1"),
            Self::Text(bytes) => {
                line('$', &bytes.len().to_string());
                into.extend_from_slice(bytes);
                into.extend_from_slice(b"\r\n");
            }
            Self::List(items) => {
                line('*', &items.len().to_string());
                items.iter().for_each(|item| item.write(protocol, into));
            }
            Self::Set(items) => {
                let kind = if protocol == RESP3 { '~' } else { '*' };
                line(kind, &items.len().to_string());
                items.iter().for_each(|item| item.write(protocol, into));
            }
            Self::Map(pairs) => {
                if protocol == RESP3 {
                    line('%', &pairs.len().to_string());
                } else {
                    line('*', &(pairs.len() * 2).to_string());
                }
                for (key, value) in pairs {
                    key.write(protocol, into);
                    value.write(protocol, into);
                }
            }
            Self::Raw(bytes) => into.extend_from_slice(bytes),
        }
    }
}

pub(crate) fn acceptor(cert: &[u8], key: &[u8]) -> io::Result<TlsAcceptor> {
    let invalid = |error: String| io::Error::new(io::ErrorKind::InvalidInput, error);
    let certs = CertificateDer::pem_slice_iter(cert)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| invalid(error.to_string()))?;
    let key = PrivateKeyDer::from_pem_slice(key).map_err(|error| invalid(error.to_string()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| invalid(error.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| invalid(error.to_string()))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub(crate) async fn serve(
    listener: TcpListener,
    state: Arc<Mutex<State>>,
    acceptor: Option<TlsAcceptor>,
) {
    while let Ok((stream, _)) = listener.accept().await {
        let state = Arc::clone(&state);
        let acceptor = acceptor.clone();
        // A connection that breaks is the client's to notice.
        tokio::spawn(async move {
            match acceptor {
                Some(acceptor) => talk(acceptor.accept(stream).await?, state).await,
                None => talk(stream, state).await,
            }
        });
    }
}

async fn talk(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    state: Arc<Mutex<State>>,
) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut session = {
        let state = state.lock().map_err(|_| broken("the state is poisoned"))?;
        Session {
            protocol: RESP2,
            logged_in: state.options.login.is_none(),
            queue: None,
            asked: false,
        }
    };
    while let Some(command) = read_command(&mut stream).await? {
        let name = upper(&command[0]);
        let (reply, stalled) = {
            let mut state = state.lock().map_err(|_| broken("the state is poisoned"))?;
            let line = joined(&command);
            state.received.push(line);
            let stalled = state.options.stalled.contains(&name);
            (answer(&mut state, &mut session, &name, command), stalled)
        };
        if stalled {
            std::future::pending::<()>().await;
        }
        let mut bytes = Vec::new();
        reply.write(session.protocol, &mut bytes);
        stream.write_all(&bytes).await?;
        stream.flush().await?;
        if name == "QUIT" || bytes.is_empty() {
            break;
        }
    }
    stream.shutdown().await
}

fn broken(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

/// Reads one command: an array of bulk strings. `None` once the client hangs up.
async fn read_command(
    stream: &mut (impl AsyncBufReadExt + Unpin),
) -> io::Result<Option<Vec<Bytes>>> {
    let Some(count) = read_count(stream, '*').await? else {
        return Ok(None);
    };
    let mut words = Vec::new();
    for _ in 0..count {
        let length = read_count(stream, '$')
            .await?
            .ok_or_else(|| broken("the command ends early"))?;
        let mut word = vec![0; length + 2];
        stream.read_exact(&mut word).await?;
        word.truncate(length);
        words.push(word);
    }
    if words.is_empty() {
        return Err(broken("the command is empty"));
    }
    Ok(Some(words))
}

async fn read_count(
    stream: &mut (impl AsyncBufReadExt + Unpin),
    kind: char,
) -> io::Result<Option<usize>> {
    let mut line = String::new();
    if stream.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    line.strip_prefix(kind)
        .and_then(|count| count.trim_end().parse().ok())
        .map(Some)
        .ok_or_else(|| broken("not a command"))
}

fn upper(word: &[u8]) -> String {
    String::from_utf8_lossy(word).to_uppercase()
}

fn joined(command: &[Bytes]) -> String {
    command
        .iter()
        .map(|word| String::from_utf8_lossy(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The reply `replies` hold for this command.
fn canned(replies: &[(String, Bytes)], command: &[Bytes]) -> Option<Out> {
    let line = joined(command);
    let (_, raw) = replies.iter().find(|(text, _)| *text == line)?;
    Some(Out::Raw(raw.clone()))
}

fn answer(state: &mut State, session: &mut Session, name: &str, command: Vec<Bytes>) -> Out {
    if matches!(name, "HELLO" | "AUTH" | "ASKING")
        && let Some(reply) = canned(&state.options.canned, &command)
    {
        return reply;
    }
    let asked = std::mem::take(&mut session.asked);
    let arguments = &command[1..];
    match name {
        // Looked up before the login is asked for, as Redis does.
        "HELLO" | "ACL" if state.options.resp2_only => return old_unknown(&command),
        "HELLO" => return hello(state, session, arguments),
        "AUTH" if state.options.resp2_only => return old_login(state, session, arguments),
        "AUTH" => return login(state, session, arguments),
        "QUIT" => return execute(state, name, &command),
        _ if !session.logged_in => return Out::error(NO_LOGIN),
        "ASKING" if state.options.cluster => {
            session.asked = true;
            return Out::Status("OK");
        }
        "SELECT" if state.options.cluster && arguments != [b"0"] => {
            return Out::error("ERR SELECT is not allowed in cluster mode");
        }
        "MULTI" if session.queue.is_some() => {
            return Out::error("ERR MULTI calls can not be nested");
        }
        "MULTI" => {
            session.queue = Some(Vec::new());
            return Out::Status("OK");
        }
        "EXEC" => {
            let Some(queue) = session.queue.take() else {
                return Out::error("ERR EXEC without MULTI");
            };
            let replies = queue
                .into_iter()
                .map(|command| execute(state, &upper(&command[0]), &command))
                .collect();
            return Out::List(replies);
        }
        "DISCARD" => {
            return match session.queue.take() {
                Some(_) => Out::Status("OK"),
                None => Out::error("ERR DISCARD without MULTI"),
            };
        }
        _ => {}
    }
    if let Some(queue) = &mut session.queue {
        queue.push(command);
        return Out::Status("QUEUED");
    }
    if !asked && let Some(reply) = canned(&state.importing, &command) {
        return reply;
    }
    execute(state, name, &command)
}

fn hello(state: &State, session: &mut Session, arguments: &[Bytes]) -> Out {
    let protocol = match arguments.first().map(Vec::as_slice) {
        None => session.protocol,
        Some(b"2") => RESP2,
        Some(b"3") => RESP3,
        Some(_) => return Out::error("NOPROTO unsupported protocol version"),
    };
    if let Some([option, user, password]) = arguments.get(1..4)
        && option.eq_ignore_ascii_case(b"AUTH")
        && let Out::Error(error) = login(state, session, &[user.clone(), password.clone()])
    {
        return Out::Error(error);
    }
    if !session.logged_in {
        return Out::error(
            "NOAUTH HELLO must be called with the client already authenticated, otherwise the HELLO <proto> AUTH <user> <pass> option can be used to authenticate the client and select the RESP protocol version at the same time",
        );
    }
    session.protocol = protocol;
    let mode = if state.options.cluster {
        "cluster"
    } else {
        "standalone"
    };
    Out::Map(vec![
        (Out::text("server"), Out::text("redis")),
        (Out::text("version"), Out::text(VERSION)),
        (Out::text("proto"), Out::Integer(i64::from(protocol))),
        (Out::text("id"), Out::Integer(1)),
        (Out::text("mode"), Out::text(mode)),
        (Out::text("role"), Out::text("master")),
        (Out::text("modules"), Out::List(Vec::new())),
    ])
}

fn login(state: &State, session: &mut Session, arguments: &[Bytes]) -> Out {
    let (user, password) = match arguments {
        [_] if state.options.login.is_none() => return Out::error(NO_PASSWORD),
        [password] => (DEFAULT_USER.as_bytes(), password),
        [user, password] => (user.as_slice(), password),
        _ => return arity("auth"),
    };
    // Without a login of its own, a server knows the default user, and lets it in with anything.
    let right = match &state.options.login {
        Some((name, secret)) => user == name.as_bytes() && password == secret.as_bytes(),
        None => user == DEFAULT_USER.as_bytes(),
    };
    if !right {
        return Out::error(WRONG_LOGIN);
    }
    session.logged_in = true;
    Out::Status("OK")
}

/// A server before Redis 6 has one password and no users.
fn old_login(state: &State, session: &mut Session, arguments: &[Bytes]) -> Out {
    let [password] = arguments else {
        return arity("auth");
    };
    match &state.options.login {
        None => Out::error(OLD_NO_PASSWORD),
        Some((_, secret)) if password != secret.as_bytes() => Out::error(OLD_WRONG_LOGIN),
        Some(_) => {
            session.logged_in = true;
            Out::Status("OK")
        }
    }
}

fn arity(name: &str) -> Out {
    Out::error(format!(
        "ERR wrong number of arguments for '{}' command",
        name.to_lowercase()
    ))
}

fn unknown(name: &[u8]) -> Out {
    Out::error(format!(
        "ERR unknown command '{}', with args beginning with: ",
        String::from_utf8_lossy(name)
    ))
}

/// The words of a server before Redis 7, which repeats the arguments and cuts them short.
fn old_unknown(command: &[Bytes]) -> Out {
    let mut repeated = String::new();
    for argument in &command[1..] {
        let Some(left) = REPEATED_BYTES
            .checked_sub(repeated.len())
            .filter(|left| *left > 0)
        else {
            break;
        };
        let cut = &argument[..argument.len().min(left)];
        repeated.push_str(&format!("`{}`, ", String::from_utf8_lossy(cut)));
    }
    Out::error(format!(
        "ERR unknown command `{}`, with args beginning with: {repeated}",
        String::from_utf8_lossy(&command[0])
    ))
}

fn count(length: usize) -> Out {
    Out::Integer(i64::try_from(length).unwrap_or(i64::MAX))
}

fn number(word: &[u8]) -> Option<i64> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

fn execute(state: &mut State, name: &str, command: &[Bytes]) -> Out {
    if let Some(reply) = canned(&state.options.canned, command) {
        return reply;
    }
    let keys = &mut state.keys;
    match (name, &command[1..]) {
        ("PING", []) => Out::Status("PONG"),
        ("QUIT", _) => Out::Status("OK"),
        ("PING" | "ECHO", [text]) => Out::text(text),
        ("SELECT", [database]) => match number(database) {
            Some(0..DATABASES) => Out::Status("OK"),
            Some(_) => Out::error("ERR DB index is out of range"),
            None => Out::error(NOT_AN_INTEGER),
        },
        ("INFO", _) => {
            let version = if state.options.resp2_only {
                OLD_VERSION
            } else {
                VERSION
            };
            Out::text(format!("# Server\r\nredis_version:{version}\r\n"))
        }
        ("DBSIZE", []) => count(keys.len()),
        ("KEYS", [_]) => Out::List(keys.keys().map(Out::text).collect()),
        ("FLUSHALL", _) => {
            keys.clear();
            Out::Status("OK")
        }
        ("PUBLISH", [_, _]) => Out::Integer(0),
        ("DEL", names) if !names.is_empty() => count(
            names
                .iter()
                .filter(|name| keys.remove(*name).is_some())
                .count(),
        ),
        ("EXISTS", names) if !names.is_empty() => {
            count(names.iter().filter(|name| keys.contains_key(*name)).count())
        }
        ("TYPE", [key]) => Out::Status(match keys.get(key) {
            None => "none",
            Some(Entry::Text(_)) => "string",
            Some(Entry::List(_)) => "list",
            Some(Entry::Set(_)) => "set",
            Some(Entry::Hash(_)) => "hash",
            Some(Entry::Stream(_)) => "stream",
        }),
        ("GET", [key]) => match keys.get(key) {
            None => Out::Nothing,
            Some(Entry::Text(text)) => Out::text(text),
            Some(_) => Out::error(WRONG_TYPE),
        },
        ("SET", [key, value, ..]) => {
            keys.insert(key.clone(), Entry::Text(value.clone()));
            Out::Status("OK")
        }
        ("INCR", [key]) => {
            let old = match keys.get(key) {
                None => Some(0),
                Some(Entry::Text(text)) => number(text),
                Some(_) => return Out::error(WRONG_TYPE),
            };
            let Some(new) = old.and_then(|old| old.checked_add(1)) else {
                return Out::error(NOT_AN_INTEGER);
            };
            keys.insert(key.clone(), Entry::Text(new.to_string().into_bytes()));
            Out::Integer(new)
        }
        ("HSET", [key, pairs @ ..]) if !pairs.is_empty() && pairs.len() % 2 == 0 => {
            let entry = keys
                .entry(key.clone())
                .or_insert_with(|| Entry::Hash(BTreeMap::new()));
            let Entry::Hash(hash) = entry else {
                return Out::error(WRONG_TYPE);
            };
            let before = hash.len();
            for [field, value] in pairs.as_chunks::<2>().0 {
                hash.insert(field.clone(), value.clone());
            }
            count(hash.len() - before)
        }
        ("HGETALL", [key]) => match keys.get(key) {
            None => Out::Map(Vec::new()),
            Some(Entry::Hash(hash)) => Out::Map(
                hash.iter()
                    .map(|(field, value)| (Out::text(field), Out::text(value)))
                    .collect(),
            ),
            Some(_) => Out::error(WRONG_TYPE),
        },
        ("RPUSH", [key, items @ ..]) if !items.is_empty() => {
            let entry = keys
                .entry(key.clone())
                .or_insert_with(|| Entry::List(Vec::new()));
            let Entry::List(list) = entry else {
                return Out::error(WRONG_TYPE);
            };
            list.extend_from_slice(items);
            count(list.len())
        }
        ("LRANGE", [key, from, to]) => {
            let (Some(from), Some(to)) = (number(from), number(to)) else {
                return Out::error(NOT_AN_INTEGER);
            };
            match keys.get(key) {
                None => Out::List(Vec::new()),
                Some(Entry::List(list)) => Out::List(range(list, from, to)),
                Some(_) => Out::error(WRONG_TYPE),
            }
        }
        ("SADD", [key, members @ ..]) if !members.is_empty() => {
            let entry = keys
                .entry(key.clone())
                .or_insert_with(|| Entry::Set(BTreeSet::new()));
            let Entry::Set(set) = entry else {
                return Out::error(WRONG_TYPE);
            };
            count(
                members
                    .iter()
                    .filter(|member| set.insert((*member).clone()))
                    .count(),
            )
        }
        ("SCARD", [key]) => match keys.get(key) {
            None => Out::Integer(0),
            Some(Entry::Set(set)) => count(set.len()),
            Some(_) => Out::error(WRONG_TYPE),
        },
        // An id is what the caller names: `*` would need a clock.
        ("XADD", [key, id, pairs @ ..]) if !pairs.is_empty() && pairs.len() % 2 == 0 => {
            let entry = keys
                .entry(key.clone())
                .or_insert_with(|| Entry::Stream(Vec::new()));
            let Entry::Stream(entries) = entry else {
                return Out::error(WRONG_TYPE);
            };
            entries.push((id.clone(), pairs.to_vec()));
            Out::text(id)
        }
        // The whole stream only, `- +`, cut by COUNT.
        ("XRANGE", [key, from, to, limit @ ..]) if from == b"-" && to == b"+" => {
            let limit = match limit {
                [] => usize::MAX,
                [_, most] => number(most)
                    .and_then(|most| usize::try_from(most).ok())
                    .unwrap_or(0),
                _ => return Out::error("ERR syntax error"),
            };
            match keys.get(key) {
                None => Out::List(Vec::new()),
                Some(Entry::Stream(entries)) => Out::List(
                    entries
                        .iter()
                        .take(limit)
                        .map(|(id, fields)| {
                            let fields = fields.iter().map(Out::text).collect();
                            Out::List(vec![Out::text(id), Out::List(fields)])
                        })
                        .collect(),
                ),
                Some(_) => Out::error(WRONG_TYPE),
            }
        }
        ("SMEMBERS", [key]) => match keys.get(key) {
            None => Out::Set(Vec::new()),
            Some(Entry::Set(set)) => Out::Set(set.iter().map(Out::text).collect()),
            Some(_) => Out::error(WRONG_TYPE),
        },
        (
            "ECHO" | "SELECT" | "KEYS" | "PUBLISH" | "DEL" | "EXISTS" | "TYPE" | "GET" | "SET"
            | "INCR" | "HSET" | "HGETALL" | "RPUSH" | "LRANGE" | "SADD" | "SCARD" | "SMEMBERS"
            | "XADD" | "XRANGE",
            _,
        ) => arity(name),
        _ => unknown(&command[0]),
    }
}

/// `list[from..=to]` as Redis counts: a negative index counts from the end.
fn range(list: &[Bytes], from: i64, to: i64) -> Vec<Out> {
    let length = i64::try_from(list.len()).unwrap_or(i64::MAX);
    let place = |index: i64| if index < 0 { length + index } else { index };
    let from = usize::try_from(place(from)).unwrap_or(0);
    let Ok(to) = usize::try_from(place(to)) else {
        return Vec::new();
    };
    list.iter()
        .take(to.saturating_add(1))
        .skip(from)
        .map(Out::text)
        .collect()
}
