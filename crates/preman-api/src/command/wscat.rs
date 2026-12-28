//! A WebSocket request as `wscat` words (record 152).

use preman_http::request::BuiltHttpRequest;
use preman_websocket::handshake::OWNED_HEADERS;

use super::plan::{CommandCerts, CommandWords, Unexpressed};

const WSCAT_COMMAND: &str = "wscat";
const CONNECT_FLAG: &str = "-c";
const HEADER_FLAG: &str = "-H";
const SUBPROTOCOL_FLAG: &str = "-s";
const EXECUTE_FLAG: &str = "-x";
const NO_CHECK_FLAG: &str = "-n";
const CA_FLAG: &str = "--ca";
const CERT_FLAG: &str = "--cert";
const KEY_FLAG: &str = "--key";
const HEADER_SEPARATOR: &str = ": ";
const PROTOCOL_HEADER: &str = "sec-websocket-protocol";
const PROTOCOL_SEPARATOR: char = ',';

const SEVERAL_REASON: &str =
    "wscat before 6.1 sends only one message with -x; type it once it has connected";
const BINARY_REASON: &str = "wscat sends text only";
const REDIRECT_FIELD: &str = "redirects";
const REDIRECT_REASON: &str = "preman follows them; add -L if your wscat has it";
const PASSPHRASE_FIELD: &str = "client key passphrase";
const PASSPHRASE_REASON: &str = "add --passphrase <passphrase> if you need it";

/// A message the request sends when it runs: `text` is `None` for a binary one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WscatMessage {
    pub name: String,
    pub text: Option<String>,
}

/// `insecure`: the request's own `strictSSL: false`, beside the run's certificates.
pub fn render_wscat(
    built: &BuiltHttpRequest,
    messages: &[WscatMessage],
    insecure: bool,
    certs: &CommandCerts,
) -> CommandWords {
    let mut words = vec![
        WSCAT_COMMAND.to_owned(),
        CONNECT_FLAG.to_owned(),
        built.url.as_str().to_owned(),
    ];
    let mut unexpressed = Vec::new();
    let mut warnings = Vec::new();
    let mut named: Vec<String> = Vec::new();
    for header in &built.headers {
        let key = header.key.trim().to_lowercase();
        let owned = OWNED_HEADERS
            .iter()
            .any(|owned| owned.eq_ignore_ascii_case(&key));
        if owned || header.disabled == Some(true) {
            continue;
        }
        if key == PROTOCOL_HEADER {
            for protocol in header.value.split(PROTOCOL_SEPARATOR).map(str::trim) {
                if !protocol.is_empty() {
                    words.extend([SUBPROTOCOL_FLAG.to_owned(), protocol.to_owned()]);
                }
            }
            continue;
        }
        if named.contains(&key) {
            warnings.push(format!(
                "header {} comes more than once, and wscat sends only the last",
                header.key
            ));
        }
        named.push(key);
        words.push(HEADER_FLAG.to_owned());
        words.push(format!("{}{HEADER_SEPARATOR}{}", header.key, header.value));
    }
    for (flag, path) in [
        (CA_FLAG, &certs.extra_ca_certs),
        (CERT_FLAG, &certs.client_cert),
        (KEY_FLAG, &certs.client_key),
    ] {
        if let Some(path) = path {
            words.extend([flag.to_owned(), path.clone()]);
        }
    }
    if insecure || certs.insecure {
        words.push(NO_CHECK_FLAG.to_owned());
    }
    for message in messages {
        let reason = match &message.text {
            None => BINARY_REASON,
            // Half of a conversation is another one, so several are all left to the reader.
            Some(_) if messages.len() > 1 => SEVERAL_REASON,
            Some(text) => {
                words.extend([EXECUTE_FLAG.to_owned(), text.clone()]);
                continue;
            }
        };
        unexpressed.push(Unexpressed::new(
            format!("message \"{}\"", message.name),
            reason,
        ));
    }
    unexpressed.push(Unexpressed::new(REDIRECT_FIELD, REDIRECT_REASON));
    if certs.passphrase {
        unexpressed.push(Unexpressed::new(PASSPHRASE_FIELD, PASSPHRASE_REASON));
    }
    CommandWords {
        words,
        unexpressed,
        warnings,
    }
}
