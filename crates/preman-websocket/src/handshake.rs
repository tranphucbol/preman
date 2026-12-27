//! The opening handshake (RFC 6455 section 4): the headers preman sets itself, and whether the
//! server's `101` answers them.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use preman_http::headers::KeyValue;
use preman_http::invoke::{
    HeaderValue, HttpInvokeOptions, HttpInvokeResult, NO_RESPONSE_STATUS, Upgraded, upgrade,
};
use sha1::{Digest, Sha1};

const UPGRADE: &str = "Upgrade";
const CONNECTION: &str = "Connection";
const KEY: &str = "Sec-WebSocket-Key";
const VERSION: &str = "Sec-WebSocket-Version";
const ACCEPT: &str = "Sec-WebSocket-Accept";
const PROTOCOL: &str = "Sec-WebSocket-Protocol";
const EXTENSIONS: &str = "Sec-WebSocket-Extensions";
/// The headers a request file cannot set: preman writes the first four, and speaks no extension, so
/// one a file asks for could only make the frames unreadable.
pub const OWNED_HEADERS: [&str; 5] = [UPGRADE, CONNECTION, KEY, VERSION, EXTENSIONS];
const WEBSOCKET: &str = "websocket";
const THE_VERSION: &str = "13";
const SWITCHING_PROTOCOLS: u16 = 101;
/// What the server appends to the key before hashing it, so an answer cannot be a cached one.
const KEY_SUFFIX: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const KEY_BYTES: usize = 16;

/// The end of a handshake. Its `response` says what was sent and answered, and warns of what preman
/// left out or found odd.
pub struct Handshake {
    pub response: HttpInvokeResult,
    pub outcome: Outcome,
}

pub enum Outcome {
    Open {
        connection: Upgraded,
        /// The one of the offered protocols the server picked.
        protocol: Option<String>,
    },
    /// The server answered, but not with a WebSocket: why.
    Refused(String),
    /// No answer came: why.
    Failed(String),
}

/// Opens a WebSocket at `options.url`, whose scheme is `ws` or `wss`. `options.timeout_ms` is for
/// the whole handshake, redirects included.
pub async fn connect(mut options: HttpInvokeOptions<'_>) -> Handshake {
    let mut warnings = own_headers(&mut options.headers);
    let key = new_key();
    for (name, value) in [
        (UPGRADE, WEBSOCKET),
        (CONNECTION, UPGRADE),
        (KEY, &key),
        (VERSION, THE_VERSION),
    ] {
        options.headers.push(KeyValue {
            key: name.to_owned(),
            value: value.to_owned(),
            disabled: None,
        });
    }
    let offered = offered(&options.headers);

    let (mut response, upgraded) = upgrade(options).await;
    let outcome = match upgraded {
        Some(connection) => match judge(&response, &key, &offered) {
            Ok(protocol) => {
                if protocol.is_none() && !offered.is_empty() {
                    warnings.push(format!(
                        "the server picked none of the offered protocols: {}",
                        offered.join(", ")
                    ));
                }
                Outcome::Open {
                    connection,
                    protocol,
                }
            }
            Err(why) => Outcome::Refused(why),
        },
        None if response.status_code == NO_RESPONSE_STATUS => {
            Outcome::Failed(response.message.clone())
        }
        None => Outcome::Refused(format!(
            "the server answered {} instead of {SWITCHING_PROTOCOLS}",
            format!("{} {}", response.status_code, response.status_message).trim_end()
        )),
    };
    warnings.append(&mut response.warnings);
    response.warnings = warnings;
    Handshake { response, outcome }
}

/// Takes the headers preman sets itself out of the author's, with a warning for each.
fn own_headers(headers: &mut Vec<KeyValue>) -> Vec<String> {
    let mut warnings = Vec::new();
    headers.retain(|header| {
        let owned = OWNED_HEADERS
            .iter()
            .any(|owned| owned.eq_ignore_ascii_case(header.key.trim()));
        if owned && header.disabled != Some(true) {
            warnings.push(format!(
                "header {} is not sent: a WebSocket handshake sets it itself",
                header.key
            ));
        }
        !owned
    });
    warnings
}

fn new_key() -> String {
    let mut bytes = [0; KEY_BYTES];
    // The key only tells this answer from a cached one, so a fixed one still opens a connection.
    let _ = getrandom::fill(&mut bytes);
    STANDARD.encode(bytes)
}

fn offered(headers: &[KeyValue]) -> Vec<String> {
    headers
        .iter()
        .filter(|header| header.disabled != Some(true) && header.key.eq_ignore_ascii_case(PROTOCOL))
        .flat_map(|header| words(&header.value))
        .map(str::to_owned)
        .collect()
}

/// The protocol of a `101` that answers this handshake, or what is wrong with it.
fn judge(
    response: &HttpInvokeResult,
    key: &str,
    offered: &[String],
) -> Result<Option<String>, String> {
    let has = |name: &str, wanted: &str| {
        values(response, name).any(|value| words(value).any(|w| w.eq_ignore_ascii_case(wanted)))
    };
    if !has(UPGRADE, WEBSOCKET) || !has(CONNECTION, UPGRADE) {
        return Err(format!(
            "the server's {SWITCHING_PROTOCOLS} does not switch to a WebSocket"
        ));
    }
    let expected = STANDARD.encode(Sha1::digest(format!("{key}{KEY_SUFFIX}")));
    if !values(response, ACCEPT).eq([expected.as_str()]) {
        return Err(format!(
            "the server's {ACCEPT} does not answer the key that was sent"
        ));
    }
    if let Some(extension) = values(response, EXTENSIONS).flat_map(words).next() {
        return Err(format!(
            "the server uses the extension \"{extension}\", which was not offered"
        ));
    }
    let mut picked = values(response, PROTOCOL).flat_map(words);
    match (picked.next(), picked.next()) {
        (None, _) => Ok(None),
        (Some(one), None) if offered.iter().any(|offer| offer == one) => Ok(Some(one.to_owned())),
        (Some(one), None) => Err(format!(
            "the server picked the protocol \"{one}\", which was not offered"
        )),
        (Some(_), Some(_)) => Err("the server picked more than one protocol".to_owned()),
    }
}

fn values<'a>(response: &'a HttpInvokeResult, name: &'a str) -> impl Iterator<Item = &'a str> {
    response
        .headers
        .iter()
        .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
        .flat_map(|(_, value)| match value {
            HeaderValue::One(one) => std::slice::from_ref(one),
            HeaderValue::Many(many) => many.as_slice(),
        })
        .map(String::as_str)
}

/// The members of a comma-separated header.
fn words(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
}
