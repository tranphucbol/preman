use std::io;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::frame::{
    BINARY, CLOSE, CONTINUATION, FINAL, PING, PONG, RESERVED, TEXT, frame, read_frame,
};
use crate::{Left, Log, Received};

/// Policy violation, the close code of a server that refuses what it was told.
const UNHAPPY: u16 = 1008;
/// Clears a terminal that prints it as it came.
const ESCAPES: &str = "before\u{1b}[2Jafter";
/// What RFC 6455 appends to a client's key before hashing it.
const KEY_SUFFIX: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const KEY_HEADER: &str = "sec-websocket-key";
const PROTOCOL_HEADER: &str = "sec-websocket-protocol";
const REFUSAL: &str = "no token";
const PING_PAYLOAD: &[u8] = b"are you there";
const PONG_TEXT: &str = "pong";
const NOT_UTF8: [u8; 2] = [0xc3, 0x28];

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

pub(crate) async fn serve(listener: TcpListener, log: Arc<Log>, acceptor: Option<TlsAcceptor>) {
    while let Ok((stream, _)) = listener.accept().await {
        let log = Arc::clone(&log);
        let acceptor = acceptor.clone();
        // A connection that breaks is the client's to notice.
        tokio::spawn(async move {
            match acceptor {
                Some(acceptor) => talk(acceptor.accept(stream).await?, &log).await,
                None => talk(stream, &log).await,
            }
        });
    }
}

/// How the server behaves on one path.
enum Part {
    Echo,
    /// These bytes right after the head, then nothing but the answer to the client's close.
    Say(Vec<u8>),
    /// These bytes, then the end of the connection once the client answered them.
    Close(Vec<u8>),
    Drop,
    Ping,
    /// The connection stays open and nothing more is read from it.
    Stall,
}

fn part(path: &str) -> Option<Part> {
    let mut words = path.trim_start_matches('/').splitn(3, '/');
    let name = words.next()?;
    let mut number = |or: usize| words.next().map_or(Some(or), |word| word.parse().ok());
    Some(match name {
        "echo" | "protocol" | "no-protocol" | "bad-accept" | "extension" => Part::Echo,
        "silent" => Part::Say(Vec::new()),
        "ping" => Part::Ping,
        "stall" => Part::Stall,
        "escape" => {
            let mut reason = UNHAPPY.to_be_bytes().to_vec();
            reason.extend(ESCAPES.as_bytes());
            let text = frame(FINAL | TEXT, ESCAPES.as_bytes());
            Part::Close([text, frame(FINAL | CLOSE, &reason)].concat())
        }
        "drop" => Part::Drop,
        "push" => Part::Say(
            (1..=number(1)?)
                .flat_map(|n| frame(FINAL | TEXT, format!("message {n}").as_bytes()))
                .collect(),
        ),
        "huge" => Part::Say(frame(FINAL | TEXT, &vec![b'a'; number(0)?])),
        "bad-utf8" => Part::Say(frame(FINAL | TEXT, &NOT_UTF8)),
        "broken" => Part::Say(frame(FINAL | RESERVED | TEXT, b"compressed?")),
        "fragments" => Part::Say(
            [
                frame(TEXT, b"one "),
                frame(CONTINUATION, b"whole "),
                frame(FINAL | PING, PING_PAYLOAD),
                frame(FINAL | CONTINUATION, b"message"),
            ]
            .concat(),
        ),
        "close" => {
            let code = u16::try_from(number(0)?).ok()?;
            let mut payload = Vec::new();
            if code != 0 {
                payload.extend(code.to_be_bytes());
                payload.extend(words.next().unwrap_or_default().as_bytes());
            }
            Part::Close(frame(FINAL | CLOSE, &payload))
        }
        _ => return None,
    })
}

async fn talk(stream: impl AsyncRead + AsyncWrite + Unpin, log: &Log) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut head = String::new();
    loop {
        if stream.read_line(&mut head).await? == 0 {
            return Ok(());
        }
        if head.ends_with("\r\n\r\n") {
            break;
        }
    }
    let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
    let path = target.split('?').next().unwrap_or_default();
    let answer = answer(path, &head);
    let part = answer.is_none().then(|| part(path)).flatten();
    let switching = switching(path, &head);
    log.write(|seen| seen.heads.push(head));

    let (answer, part) = match (answer, part) {
        (None, Some(part)) => (switching, part),
        (answer, _) => {
            let answer = answer.unwrap_or_else(|| response("404 Not Found", "", "no such path"));
            stream.write_all(answer.as_bytes()).await?;
            return stream.shutdown().await;
        }
    };
    let mut first = answer.into_bytes();
    let (echo, closing) = match &part {
        Part::Echo => (true, false),
        Part::Say(bytes) => {
            first.extend(bytes);
            (false, false)
        }
        Part::Close(bytes) => {
            first.extend(bytes);
            (false, true)
        }
        Part::Ping => {
            first.extend(frame(FINAL | PING, PING_PAYLOAD));
            (false, false)
        }
        Part::Drop | Part::Stall => (false, false),
    };
    stream.write_all(&first).await?;
    stream.flush().await?;
    if matches!(part, Part::Drop) {
        return stream.shutdown().await;
    }
    if matches!(part, Part::Stall) {
        std::future::pending::<()>().await;
    }
    let left = converse(&mut stream, log, echo, closing).await;
    log.write(|seen| {
        seen.left
            .push(left.as_ref().map_or(Left::Dropped, Left::clone));
    });
    left?;
    stream.shutdown().await
}

/// The answers that are no connection.
fn answer(path: &str, head: &str) -> Option<String> {
    if let Some(status) = path.strip_prefix("/refuse/") {
        return Some(response(&format!("{status} Refused"), "", REFUSAL));
    }
    if let Some(to) = path.strip_prefix("/redirect") {
        return Some(response("302 Found", &format!("Location: {to}\r\n"), ""));
    }
    header(head, KEY_HEADER)
        .is_none()
        .then(|| response("426 Upgrade Required", "", "this is a WebSocket"))
}

fn response(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn switching(path: &str, head: &str) -> String {
    let key = header(head, KEY_HEADER).unwrap_or_default();
    let hashed = if path == "/bad-accept" { "" } else { key };
    let accept = STANDARD.encode(Sha1::digest(format!("{hashed}{KEY_SUFFIX}")));
    let offered = header(head, PROTOCOL_HEADER)
        .and_then(|offered| offered.split(',').next())
        .map(str::trim);
    let protocol = match path.strip_prefix("/protocol/") {
        Some(name) => Some(name),
        None if path == "/no-protocol" => None,
        None => offered,
    };
    let mut answer = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n"
    );
    if let Some(protocol) = protocol {
        answer.push_str(&format!("Sec-WebSocket-Protocol: {protocol}\r\n"));
    }
    if path == "/extension" {
        answer.push_str("Sec-WebSocket-Extensions: permessage-deflate\r\n");
    }
    answer + "\r\n"
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// Reads until the client leaves. `closing` is that the server's own close is already out.
async fn converse(
    stream: &mut (impl AsyncBufReadExt + AsyncWrite + Unpin),
    log: &Log,
    echo: bool,
    closing: bool,
) -> io::Result<Left> {
    while let Some(read) = read_frame(stream).await? {
        let reply = match read.opcode {
            TEXT | BINARY => {
                let reply = echo.then(|| frame(FINAL | read.opcode, &read.payload));
                log.write(|seen| {
                    seen.messages.push(if read.opcode == TEXT {
                        Received::Text(String::from_utf8_lossy(&read.payload).into_owned())
                    } else {
                        Received::Binary(read.payload)
                    });
                });
                reply
            }
            PONG if read.payload == PING_PAYLOAD => Some(frame(FINAL | TEXT, PONG_TEXT.as_bytes())),
            CLOSE => {
                if !closing {
                    stream
                        .write_all(&frame(FINAL | CLOSE, &read.payload))
                        .await?;
                    stream.flush().await?;
                }
                return Ok(left(&read.payload));
            }
            _ => None,
        };
        if let Some(reply) = reply {
            stream.write_all(&reply).await?;
            stream.flush().await?;
        }
    }
    Ok(Left::Dropped)
}

fn left(payload: &[u8]) -> Left {
    match payload.split_first_chunk::<2>() {
        Some((code, reason)) => Left::Closed(
            Some(u16::from_be_bytes(*code)),
            String::from_utf8_lossy(reason).into_owned(),
        ),
        None => Left::Closed(None, String::new()),
    }
}
