//! A split `wscat` command line to the fields of a WebSocket request (record 152). There is no
//! original to replay here: the options are those of wscat 6.1, read the way its commander reads them.

use indexmap::IndexMap;
use preman_errors::PremanError;
use serde::{Deserialize, Serialize};

use super::curl::{ParsedAuth, name_for_url};
use super::plan::{
    DroppedFlag, Flag, KeyValueEntry, drop_flag, require_value, strip_command, usage,
};
use super::text::js_trim;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedWscat {
    /// As written: with no scheme it is `ws://`, for wscat and for preman.
    pub url: String,
    pub headers: Vec<KeyValueEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth: Option<ParsedAuth>,
    /// `-n`: the server's certificate is not checked.
    pub no_check: bool,
    /// What each `-x` sends, in order.
    pub messages: Vec<String>,
    pub dropped: Vec<DroppedFlag>,
    pub warnings: Vec<String>,
}

const WSCAT_COMMANDS: [&str; 3] = ["wscat", "wscat.exe", "wscat.cmd"];
const SCHEME_END: &str = "://";
const DASH: &str = "-";
const END_OF_FLAGS: &str = "--";

const PROTOCOL_HEADER: &str = "Sec-WebSocket-Protocol";
const PROTOCOL_SEPARATOR: &str = ", ";
const ORIGIN_HEADER: &str = "Origin";
const HOST_HEADER: &str = "Host";
const AUTHORIZATION_HEADER: &str = "Authorization";
const BASIC_AUTH: &str = "basic";

const CERTIFICATE_REASON: &str =
    "preman reads certificates through --ssl-*, not from a request file";
const VERSION_REASON: &str = "preman speaks version 13, the one servers speak";
const WAIT_REASON: &str =
    "a run ends by the request's preman.stopAfter: after 2 quiet seconds by default";
const OUTPUT_REASON: &str = "output only";
const NO_REPRESENTATION_REASON: &str = "a request file has no field for it";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    Nothing,
    /// The next word, unless it is a flag.
    Optional,
    /// The next word, even one that starts with a dash.
    Value,
}

fn takes(name: &str) -> Takes {
    match name {
        "connect" | "header" | "execute" | "subprotocol" | "origin" | "protocol" | "wait"
        | "listen" | "host" | "auth" | "ca" | "cert" | "key" | "proxy" => Takes::Value,
        "passphrase" | "max-redirects" => Takes::Optional,
        _ => Takes::Nothing,
    }
}

fn long_name(letter: char) -> Option<&'static str> {
    Some(match letter {
        'c' => "connect",
        'H' => "header",
        'x' => "execute",
        's' => "subprotocol",
        'o' => "origin",
        'p' => "protocol",
        'w' => "wait",
        'l' => "listen",
        'n' => "no-check",
        'L' => "location",
        'P' => "show-ping-pong",
        _ => return None,
    })
}

fn drop_reason(name: &str) -> Option<&'static str> {
    Some(match name {
        "ca" | "cert" | "key" | "passphrase" => CERTIFICATE_REASON,
        "protocol" => VERSION_REASON,
        "wait" => WAIT_REASON,
        "show-ping-pong" | "slash" | "no-color" => OUTPUT_REASON,
        "proxy" | "max-redirects" => NO_REPRESENTATION_REASON,
        _ => return None,
    })
}

fn next_value(words: &[String], at: &mut usize, takes: Takes) -> Option<String> {
    let word = words.get(*at)?;
    let taken = match takes {
        Takes::Nothing => false,
        Takes::Optional => !word.starts_with(DASH),
        Takes::Value => true,
    };
    if !taken {
        return None;
    }
    *at += 1;
    Some(word.clone())
}

/// Short flags may be written together (`-nL`) and with their value attached (`-cws://host`).
fn tokenise(words: &[String]) -> (Vec<Flag>, Vec<String>) {
    let mut flags = Vec::new();
    let mut positionals = Vec::new();
    let mut at = 0;
    let mut flags_ended = false;

    while let Some(word) = words.get(at) {
        at += 1;
        if flags_ended || word == DASH || !word.starts_with(DASH) {
            positionals.push(word.clone());
            continue;
        }
        if word == END_OF_FLAGS {
            flags_ended = true;
            continue;
        }
        if let Some(rest) = word.strip_prefix(END_OF_FLAGS) {
            let (name, inline) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (rest, None),
            };
            let value = match inline {
                Some(value) => Some(value),
                None => next_value(words, &mut at, takes(name)),
            };
            flags.push(Flag {
                name: name.to_owned(),
                spelling: format!("{END_OF_FLAGS}{name}"),
                value,
            });
            continue;
        }
        let mut rest = &word[DASH.len()..];
        while let Some(letter) = rest.chars().next() {
            rest = &rest[letter.len_utf8()..];
            let name = long_name(letter);
            let takes = name.map_or(Takes::Nothing, takes);
            let value = if takes == Takes::Nothing {
                None
            } else if rest.is_empty() {
                next_value(words, &mut at, takes)
            } else {
                Some(std::mem::take(&mut rest).to_owned())
            };
            flags.push(Flag {
                name: name.map_or_else(|| letter.to_string(), str::to_owned),
                spelling: format!("{DASH}{letter}"),
                value,
            });
        }
    }
    (flags, positionals)
}

#[derive(Default)]
struct WscatState {
    url: Option<String>,
    headers: Vec<KeyValueEntry>,
    protocols: Vec<String>,
    auth: Option<ParsedAuth>,
    no_check: bool,
    messages: Vec<String>,
    dropped: Vec<DroppedFlag>,
    warnings: Vec<String>,
}

impl WscatState {
    fn remove_header(&mut self, key: &str) {
        self.headers
            .retain(|header| !header.key.eq_ignore_ascii_case(key));
    }

    /// wscat keeps its headers in an object, so the last of a name is the one it sends.
    fn set_header(&mut self, key: &str, value: &str) {
        self.remove_header(key);
        self.headers.push(KeyValueEntry::new(key, value));
    }
}

fn apply_flag(state: &mut WscatState, flag: &Flag) -> Result<(), PremanError> {
    match flag.name.as_str() {
        "connect" => state.url = Some(require_value(flag)?),
        "listen" => {
            return Err(usage(
                format!("{} serves a WebSocket; it is not a request", flag.spelling),
                vec!["import a client's command instead: wscat -c ws://host/path".into()],
            ));
        }
        "header" => {
            let value = require_value(flag)?;
            match value.split_once(':') {
                Some((key, value)) => state.set_header(js_trim(key), js_trim(value)),
                None => state.warnings.push(format!(
                    "{} {value} names no value and was ignored",
                    flag.spelling
                )),
            }
        }
        "subprotocol" => state.protocols.push(require_value(flag)?),
        "origin" => state.set_header(ORIGIN_HEADER, &require_value(flag)?),
        "host" => state.set_header(HOST_HEADER, &require_value(flag)?),
        "auth" => {
            let value = require_value(flag)?;
            let (username, password) = value.split_once(':').unwrap_or((value.as_str(), ""));
            state.auth = Some(ParsedAuth {
                kind: BASIC_AUTH.to_owned(),
                credentials: IndexMap::from([
                    ("username".to_owned(), username.to_owned()),
                    ("password".to_owned(), password.to_owned()),
                ]),
            });
        }
        "no-check" => state.no_check = true,
        "execute" => state.messages.push(require_value(flag)?),
        // preman follows redirects unless told not to.
        "location" => {}
        name => match drop_reason(name) {
            Some(reason) => {
                if takes(name) == Takes::Value {
                    require_value(flag)?;
                }
                drop_flag(&mut state.dropped, &flag.spelling, reason);
            }
            None => state.warnings.push(format!(
                "{} is not a flag preman knows; the request was imported without it",
                flag.spelling
            )),
        },
    }
    Ok(())
}

/// The request name an address proposes, never from the login in it.
pub fn name_for_address(url: &str) -> String {
    let host_at = url.find(SCHEME_END).map_or(0, |at| at + SCHEME_END.len());
    let (scheme, rest) = url.split_at(host_at);
    let authority = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let login = rest[..authority].rfind('@').map_or(0, |at| at + 1);
    name_for_url(&format!("{scheme}{}", &rest[login..]))
}

pub fn parse_wscat(words: &[String]) -> Result<ParsedWscat, PremanError> {
    let (flags, positionals) = tokenise(strip_command(words, &WSCAT_COMMANDS));
    let mut state = WscatState::default();
    for flag in &flags {
        apply_flag(&mut state, flag)?;
    }
    let Some(url) = state.url.take() else {
        return Err(usage(
            "the command names no address to connect to".into(),
            positionals
                .iter()
                .map(|word| format!("  {word}"))
                .chain(["wscat connects as `wscat -c ws://host/path`".to_owned()])
                .collect(),
        ));
    };
    for word in &positionals {
        state.warnings.push(format!(
            "\"{word}\" is not part of the request and was ignored"
        ));
    }
    if !state.protocols.is_empty() {
        let offered = state.protocols.join(PROTOCOL_SEPARATOR);
        state.set_header(PROTOCOL_HEADER, &offered);
    }
    if state.auth.is_some() {
        state.remove_header(AUTHORIZATION_HEADER);
    }
    Ok(ParsedWscat {
        url,
        headers: state.headers,
        auth: state.auth,
        no_check: state.no_check,
        messages: state.messages,
        dropped: state.dropped,
        warnings: state.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<ParsedWscat, PremanError> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        parse_wscat(&words)
    }

    fn pairs(parsed: &ParsedWscat) -> Vec<(&str, &str)> {
        parsed
            .headers
            .iter()
            .map(|header| (header.key.as_str(), header.value.as_str()))
            .collect()
    }

    #[test]
    fn given_a_command_when_parsed_then_url_headers_protocols_and_messages_are_the_request() {
        let parsed = parse(&[
            "wscat",
            "-c",
            "ws://127.0.0.1:8090/x?a=1",
            "-H",
            "A: b:c",
            "--header=X-Two:2",
            "-s",
            "orders.v2",
            "-s",
            "orders.v1",
            "-x",
            "{\"type\":\"ping\"}",
            "--execute",
            "-1",
        ])
        .unwrap();
        assert_eq!(parsed.url, "ws://127.0.0.1:8090/x?a=1");
        assert_eq!(
            pairs(&parsed),
            [
                ("A", "b:c"),
                ("X-Two", "2"),
                (PROTOCOL_HEADER, "orders.v2, orders.v1")
            ]
        );
        assert_eq!(parsed.messages, ["{\"type\":\"ping\"}", "-1"]);
        assert!(parsed.dropped.is_empty() && parsed.warnings.is_empty());
    }

    #[test]
    fn given_short_flags_written_together_when_parsed_then_each_is_read_and_the_last_takes_the_rest()
     {
        let parsed = parse(&["wscat", "-nLcwss://host/x"]).unwrap();
        assert!(parsed.no_check);
        assert_eq!(parsed.url, "wss://host/x");
    }

    #[test]
    fn given_a_header_twice_when_parsed_then_the_last_is_kept_as_wscat_sends_it() {
        let parsed = parse(&["-c", "host", "-H", "origin: a", "-H", "X: 1", "-o", "b"]).unwrap();
        assert_eq!(pairs(&parsed), [("X", "1"), (ORIGIN_HEADER, "b")]);
    }

    #[test]
    fn given_a_login_when_parsed_then_it_is_basic_auth_and_no_header_stands_against_it() {
        let parsed = parse(&[
            "-c",
            "host",
            "--auth",
            "reader:a:b",
            "-H",
            "authorization: Bearer x",
        ])
        .unwrap();
        let auth = parsed.auth.unwrap();
        assert_eq!(auth.kind, BASIC_AUTH);
        assert_eq!(auth.credentials["username"], "reader");
        assert_eq!(auth.credentials["password"], "a:b");
        assert!(parsed.headers.is_empty());
    }

    #[test]
    fn given_flags_a_request_has_no_field_for_when_parsed_then_each_is_dropped_with_its_reason() {
        let parsed = parse(&[
            "-c",
            "host",
            "--ca",
            "ca.pem",
            "--passphrase",
            "-w",
            "5",
            "--proxy",
            "p:1",
            "-p",
            "13",
            "-P",
            "--max-redirects",
            "3",
        ])
        .unwrap();
        let dropped: Vec<(&str, &str)> = parsed
            .dropped
            .iter()
            .map(|flag| (flag.flag.as_str(), flag.reason.as_str()))
            .collect();
        assert_eq!(
            dropped,
            [
                ("--ca", CERTIFICATE_REASON),
                ("--passphrase", CERTIFICATE_REASON),
                ("-w", WAIT_REASON),
                ("--proxy", NO_REPRESENTATION_REASON),
                ("-p", VERSION_REASON),
                ("-P", OUTPUT_REASON),
                ("--max-redirects", NO_REPRESENTATION_REASON),
            ]
        );
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn given_words_that_mean_nothing_when_parsed_then_each_is_warned_of() {
        let parsed = parse(&["-c", "host", "extra", "--later", "-H", "no-colon"]).unwrap();
        assert_eq!(
            parsed.warnings,
            [
                "--later is not a flag preman knows; the request was imported without it",
                "-H no-colon names no value and was ignored",
                "\"extra\" is not part of the request and was ignored",
            ]
        );
    }

    #[test]
    fn given_no_address_a_server_or_a_missing_value_when_parsed_then_it_is_refused() {
        for (words, message) in [
            (
                &["wscat", "ws://host"][..],
                "the command names no address to connect to",
            ),
            (
                &["wscat", "-l", "8080"][..],
                "-l serves a WebSocket; it is not a request",
            ),
            (&["wscat", "-c"][..], "-c needs a value"),
        ] {
            let error = parse(words).unwrap_err();
            assert_eq!(error.message, message);
            assert!(!error.details.is_empty());
        }
    }

    #[test]
    fn given_an_address_with_a_login_when_named_then_the_login_is_not_in_the_name() {
        for (url, name) in [
            ("ws://reader:secret@orders.test", "orders.test"),
            ("wss://reader:secret@orders.test/updates?x=a@b", "updates"),
            ("orders.test/live", "live"),
        ] {
            assert_eq!(name_for_address(url), name, "{url}");
        }
    }
}
