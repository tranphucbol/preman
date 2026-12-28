//! A WebSocket request's settings, and what its conversation says (record 152).

use protocol::{FieldEdit, PathStep, ResponseHead, StreamClose};
use serde_json::{Number, Value, json};

use super::body::format_bytes;
use super::request::{edit, steps, value_at};
use super::response::Tone;

pub const HANDSHAKE_TIMEOUT: &[&str] = &["settings", "handshakeTimeout"];
pub const MAX_PAYLOAD: &[&str] = &["settings", "maxPayload"];
const STRICT_SSL: &[&str] = &["settings", "strictSSL"];
const SEND: &[&str] = &["preman", "send"];
pub const MAX_MESSAGES: &[&str] = &["preman", "stopAfter", "maxMessages"];
pub const IDLE_MS: &[&str] = &["preman", "stopAfter", "idleMs"];
pub const MAX_DURATION_MS: &[&str] = &["preman", "stopAfter", "maxDurationMs"];

const PROTOCOL_HEADER: &str = "sec-websocket-protocol";
const NORMAL: u16 = 1000;
const GOING_AWAY: u16 = 1001;
const NO_CODE: u16 = 1005;
/// The connection went without a close frame.
pub const DROPPED: u16 = 1006;
/// `endedBy` of a person's Disconnect.
const BY_USER: &str = "user";
const BY_SERVER: &str = "server";
const BY_YOU: &str = "by you";
const UNAUTHORIZED: u16 = 401;
const FORBIDDEN: u16 = 403;
pub const REFUSED_TITLE: &str = "The server refused the connection";
pub const DROPPED_TEXT: &str = "The server went away without a close frame";

/// The certificate is checked unless the file says otherwise.
pub fn verifies_certificate(data: &Value) -> bool {
    value_at(data, &steps(STRICT_SSL)) != Some(&Value::Bool(false))
}

/// On is the default, so it is said by leaving the key out.
pub fn edit_verify(on: bool) -> FieldEdit {
    edit(steps(STRICT_SSL), (!on).then_some(Value::Bool(false)))
}

/// A number typed into a setting; empty takes the key out, and text stays text for a variable.
pub fn edit_number(path: &[&str], typed: &str) -> FieldEdit {
    let typed = typed.trim();
    let value = match typed.parse::<Number>() {
        _ if typed.is_empty() => None,
        Ok(number) => Some(Value::Number(number)),
        Err(_) => Some(Value::String(typed.to_owned())),
    };
    edit(steps(path), value)
}

/// The messages a run sends, by name. The file may name one without a list.
pub fn read_send(data: &Value) -> Vec<String> {
    match value_at(data, &steps(SEND)) {
        Some(Value::String(name)) => vec![name.clone()],
        Some(Value::Array(names)) => names
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// Ticks or unticks `name`. The list says "top to bottom", so what is ticked is written in the
/// order the messages show; a name no message has any more goes last, for the reader to see in YAML.
pub fn edit_send(data: &Value, shown: &[&str], name: &str, on: bool) -> FieldEdit {
    let mut ticked = read_send(data);
    ticked.retain(|each| each != name);
    if on {
        ticked.push(name.to_owned());
    }
    ticked.sort_by_key(|each| shown.iter().position(|name| name == each).unwrap_or(shown.len()));
    let path: Vec<PathStep> = steps(SEND);
    edit(path, (!ticked.is_empty()).then(|| json!(ticked)))
}

/// The subprotocol the server picked.
pub fn subprotocol(head: Option<&ResponseHead>) -> Option<&str> {
    head?
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(PROTOCOL_HEADER))
        .map(|(_, value)| value.as_str())
}

/// What RFC 6455 calls a close code.
pub fn close_name(code: u16) -> Option<&'static str> {
    Some(match code {
        NORMAL => "Normal closure",
        GOING_AWAY => "Going away",
        1002 => "Protocol error",
        1003 => "Unsupported data",
        NO_CODE => "No status received",
        DROPPED => "Abnormal closure",
        1007 => "Invalid payload",
        1008 => "Policy violation",
        1009 => "Message too big",
        1010 => "Extension required",
        1011 => "Internal error",
        1012 => "Service restart",
        1013 => "Try again later",
        1014 => "Bad gateway",
        1015 => "TLS handshake failed",
        _ => return None,
    })
}

pub fn close_tone(code: u16) -> Tone {
    match code {
        NORMAL | GOING_AWAY | NO_CODE => Tone::Ok,
        DROPPED => Tone::Danger,
        _ => Tone::Warn,
    }
}

/// The last row's words: who closed, or the server's code, its name and the reason it gave.
pub fn close_text(close: &StreamClose) -> String {
    let code = close.code;
    if close.code == DROPPED {
        return DROPPED_TEXT.to_owned();
    }
    match close.ended_by.as_str() {
        BY_USER => format!("{code} {BY_YOU}"),
        BY_SERVER => {
            let mut parts = vec![code.to_string()];
            parts.extend(close_name(code).map(str::to_owned));
            if !close.reason.is_empty() {
                parts.push(close.reason.clone());
            }
            parts.join(" ")
        }
        // preman ended it: a limit of a run, a cancel, or what the server sent.
        by => format!("{code} {by}"),
    }
}

/// Why a handshake was refused, and where to look when it was for want of a login.
pub fn refused_hint(status: u16) -> String {
    let answered = format!("It answered {status} where a WebSocket needs 101.");
    if matches!(status, UNAUTHORIZED | FORBIDDEN) {
        format!("{answered} Check the token in Auth.")
    } else {
        answered
    }
}

/// `0000  0a 06 …  ..orders`: one line of a binary message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpLine {
    pub offset: String,
    pub hex: String,
    pub text: String,
}

/// The most of a binary message that is drawn; Copy and Save take all of it.
pub const DUMP_BYTES: usize = 16 * 1024;

pub fn dump_note(len: usize) -> Option<String> {
    (len > DUMP_BYTES).then(|| {
        format!(
            "first {} of {}",
            format_bytes(DUMP_BYTES as u64),
            format_bytes(len as u64)
        )
    })
}

/// How many messages, and how many of the first are no longer held.
pub fn count_label(kept: u64, total: u64) -> String {
    let messages = if total == 1 {
        "1 message".to_owned()
    } else {
        format!("{total} messages")
    };
    match total.saturating_sub(kept) {
        0 => messages,
        gone => format!("{messages} · first {gone} not kept"),
    }
}

/// Whether a run's failure says something the last row does not: preman's reason to stop, or the
/// messages a Disconnect left unsent. A drop and the server's own code are told by the row.
pub fn tells_failure(close: &StreamClose) -> bool {
    close.code != DROPPED && close.ended_by != BY_SERVER
}

const BASE64_PAD: u8 = b'=';

/// The bytes of what the engine encoded; a character it never writes ends them.
pub fn decode_base64(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0_u32, 0_u32);
    for digit in text.bytes() {
        let value = match digit {
            b'A'..=b'Z' => digit - b'A',
            b'a'..=b'z' => digit - b'a' + 26,
            b'0'..=b'9' => digit - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        held = (held << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits).to_be_bytes()[3]);
            held &= (1 << bits) - 1;
        }
    }
    bytes
}

/// A binary message's size without decoding it.
pub fn base64_len(text: &str) -> usize {
    let digits = text
        .bytes()
        .rposition(|digit| digit != BASE64_PAD)
        .map_or(0, |at| at + 1);
    digits * 6 / 8
}

pub fn hex(bytes: &[u8]) -> String {
    let digits: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    digits.join(" ")
}

pub fn dump(bytes: &[u8], a_line: usize) -> Vec<DumpLine> {
    bytes
        .chunks(a_line.max(1))
        .enumerate()
        .map(|(at, line)| DumpLine {
            offset: format!("{:04x}", at * a_line),
            hex: hex(line),
            text: line
                .iter()
                .map(|byte| {
                    if (0x20..0x7f).contains(byte) {
                        char::from(*byte)
                    } else {
                        '.'
                    }
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::request::project;

    fn closed(code: u16, reason: &str, ended_by: &str) -> StreamClose {
        StreamClose {
            code,
            reason: reason.to_owned(),
            ended_by: ended_by.to_owned(),
        }
    }

    #[test]
    fn given_messages_ticked_in_any_order_when_written_then_the_list_is_top_to_bottom() {
        let shown = ["Subscribe", "Cancel", "Snapshot"];
        let mut data = json!({ "preman": { "send": "Snapshot" } });
        data = project(&data, &[edit_send(&data, &shown, "Subscribe", true)]);
        assert_eq!(data["preman"]["send"], json!(["Subscribe", "Snapshot"]));
        data = project(&data, &[edit_send(&data, &shown, "Subscribe", false)]);
        data = project(&data, &[edit_send(&data, &shown, "Snapshot", false)]);
        assert_eq!(data["preman"].get("send"), None);
    }

    #[test]
    fn given_a_name_no_message_has_when_another_is_ticked_then_it_stays() {
        let data = json!({ "preman": { "send": ["Gone"] } });
        let edited = project(&data, &[edit_send(&data, &["Subscribe"], "Subscribe", true)]);
        assert_eq!(edited["preman"]["send"], json!(["Subscribe", "Gone"]));
    }

    #[test]
    fn given_a_setting_when_typed_then_a_number_is_a_number_and_nothing_is_no_key() {
        let data = json!({ "settings": { "maxPayload": 10 } });
        let typed = |text: &str| project(&data, &[edit_number(MAX_PAYLOAD, text)])["settings"].clone();
        assert_eq!(typed(" 25 "), json!({ "maxPayload": 25 }));
        assert_eq!(typed("{{mb}}"), json!({ "maxPayload": "{{mb}}" }));
        assert_eq!(typed(""), json!({}));
        assert!(verifies_certificate(&data));
        let off = project(&data, &[edit_verify(false)]);
        assert!(!verifies_certificate(&off));
        assert_eq!(project(&off, &[edit_verify(true)]), data);
    }

    #[test]
    fn given_an_end_when_told_then_it_says_who_and_why() {
        let cases = [
            (closed(1000, "", "user"), "1000 by you"),
            (closed(1008, "no access", "server"), "1008 Policy violation no access"),
            (closed(4001, "", "server"), "4001"),
            (closed(1006, "", "server"), DROPPED_TEXT),
            (closed(1000, "", "idle"), "1000 idle"),
        ];
        for (close, expected) in cases {
            assert_eq!(close_text(&close), expected);
        }
        assert_eq!(
            [1000, 1005, 1006, 1008].map(close_tone),
            [Tone::Ok, Tone::Ok, Tone::Danger, Tone::Warn]
        );
    }

    #[test]
    fn given_a_refusal_when_told_then_only_a_missing_login_points_to_auth() {
        assert_eq!(
            refused_hint(401),
            "It answered 401 where a WebSocket needs 101. Check the token in Auth."
        );
        assert_eq!(refused_hint(404), "It answered 404 where a WebSocket needs 101.");
    }

    #[test]
    fn given_base64_when_decoded_then_it_is_the_bytes_and_their_count() {
        for (text, bytes) in [
            ("", &b""[..]),
            ("aGk=", b"hi"),
            ("aGVsbG8=", b"hello"),
            ("/+8A", &[0xff, 0xef, 0]),
        ] {
            assert_eq!(decode_base64(text), bytes, "{text}");
            assert_eq!(base64_len(text), bytes.len(), "{text}");
        }
    }

    #[test]
    fn given_more_messages_than_are_kept_when_counted_then_it_says_how_many_are_gone() {
        assert_eq!(count_label(1, 1), "1 message");
        assert_eq!(count_label(1000, 1284), "1284 messages · first 284 not kept");
        assert_eq!(dump_note(DUMP_BYTES), None);
        assert!(dump_note(DUMP_BYTES + 1).is_some_and(|note| note.starts_with("first ")));
    }

    #[test]
    fn given_bytes_when_dumped_then_each_line_has_its_offset_and_its_text() {
        let lines = dump(b"\n\x06orders\x10\x01", 8);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].hex, "0a 06 6f 72 64 65 72 73");
        assert_eq!(lines[0].text, "..orders");
        assert_eq!((lines[1].offset.as_str(), lines[1].hex.as_str()), ("0008", "10 01"));
    }
}
