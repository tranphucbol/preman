//! A Postman `websocket-message`: `{contentType, content}` turned into what goes on the wire.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use preman_errors::PremanError;

/// Postman's `contentType` values.
pub const CONTENT_TYPES: [&str; 6] = ["text", "json", "xml", "html", "hex", "base64"];
const JSON: &str = "json";
const TEXT: &str = "text";
const HEX_RADIX: u32 = 16;

/// One message, sent or received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    Text(String),
    Binary(Vec<u8>),
}

impl Payload {
    /// Its size on the wire, in bytes.
    pub fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Binary(bytes) => bytes.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What `content` is sent as: text for the four text formats, bytes for `hex` and `base64`. JSON is
/// not checked or reformatted, but its comments are blanked: they are the author's, not the server's.
/// `subject` starts the error: `message "Subscribe"`.
pub fn encode(subject: &str, content_type: &str, content: &str) -> Result<Payload, PremanError> {
    let encoded = match content_type {
        "text" | "xml" | "html" => Ok(Payload::Text(content.to_owned())),
        "json" => preman_json::mask_comments(content.to_owned()).map(Payload::Text),
        "hex" => decode_hex(content).map(Payload::Binary),
        "base64" => STANDARD
            .decode(content.split_whitespace().collect::<String>())
            .map(Payload::Binary)
            .map_err(|error| format!("is not valid base64: {error}")),
        _ => Err(format!(
            "has the unknown contentType \"{content_type}\"; use one of: {}",
            CONTENT_TYPES.join(", ")
        )),
    };
    encoded.map_err(|why| PremanError::new(format!("{subject} {why}")))
}

/// `content` without its comments, which only `json` has. Before the variables are filled: a comment
/// may name one nobody set, and a value may look like a comment.
pub fn without_comments(
    subject: &str,
    content_type: &str,
    content: &str,
) -> Result<String, PremanError> {
    if content_type != JSON {
        return Ok(content.to_owned());
    }
    preman_json::mask_comments(content.to_owned())
        .map_err(|why| PremanError::new(format!("{subject} {why}")))
}

/// What to [`encode`] a content of [`without_comments`] as once its variables are filled.
pub fn filled_type(content_type: &str) -> &str {
    if content_type == JSON {
        TEXT
    } else {
        content_type
    }
}

/// Hex digits, with any whitespace between them ignored so a dump can be pasted as it is.
fn decode_hex(content: &str) -> Result<Vec<u8>, String> {
    let digits = content
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| {
            c.to_digit(HEX_RADIX)
                .map(|digit| digit as u8)
                .ok_or_else(|| format!("is not valid hex: \"{c}\" is not a hex digit"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (pairs, odd) = digits.as_chunks::<2>();
    if !odd.is_empty() {
        return Err("is not valid hex: it has an odd number of digits".to_owned());
    }
    Ok(pairs.iter().map(|[high, low]| high << 4 | low).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUBJECT: &str = "message \"Subscribe\"";

    #[test]
    fn given_each_content_type_when_encoded_then_the_payload_is_text_or_bytes() {
        for kind in ["text", "json", "xml", "html"] {
            assert_eq!(
                encode(SUBJECT, kind, " <a>1</a>\n"),
                Ok(Payload::Text(" <a>1</a>\n".to_owned())),
                "{kind}"
            );
        }
        let bytes = Ok(Payload::Binary(vec![0xde, 0xad, 0xbe, 0xef]));
        assert_eq!(encode(SUBJECT, "hex", "de ad\nBE EF"), bytes);
        // Wrapped, as `base64` and a certificate write it.
        assert_eq!(encode(SUBJECT, "base64", "3q2+\r\n  7w==\n"), bytes);
    }

    #[test]
    fn given_json_with_comments_when_sent_then_they_are_removed() {
        let sent = encode(
            SUBJECT,
            "json",
            "{\n  // staging key\n  \"url\": \"ws://a\", /* x */ \"id\": 1\n}",
        );
        let Ok(Payload::Text(sent)) = sent else {
            panic!("{sent:?}");
        };
        assert!(!sent.contains("staging") && !sent.contains('x'), "{sent}");
        assert!(sent.contains("\"url\": \"ws://a\","), "{sent}");
    }

    #[test]
    fn given_bad_hex_base64_or_type_when_encoded_then_the_error_says_why() {
        for (kind, content, why) in [
            ("hex", "abc", "odd number"),
            ("hex", "+f", "\"+\" is not a hex digit"),
            ("base64", "!!", "not valid base64"),
            ("yaml", "a: 1", "text, json, xml, html, hex, base64"),
        ] {
            let error = encode(SUBJECT, kind, content).expect_err(kind).message;
            assert!(error.starts_with(SUBJECT) && error.contains(why), "{error}");
        }
    }
}
