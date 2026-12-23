//! The Redis protocol, RESP2 and RESP3: commands out, replies in.
//!
//! A reply is read as it arrives and kept up to a budget. There reading stops: a connection carries
//! one command, so nothing after the kept part is needed (record 138).

use std::mem::size_of;

use bytes::{Buf, BytesMut};

use crate::reply::Reply;

const CRLF: &[u8] = b"\r\n";
/// The longest line a server may send: a status, an error or a count.
const MAX_LINE_BYTES: usize = 64 * 1024;
/// Dropping and printing a reply recurse, so nesting is bounded; Redis's own stays below ten.
const MAX_DEPTH: usize = 128;
/// The format and its colon that start a verbatim string: `txt:`.
const VERBATIM_PREFIX: usize = 4;

/// `arguments` as the array of bulk strings a server reads as one command.
pub(crate) fn encode(arguments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", arguments.len()).into_bytes();
    for argument in arguments {
        out.extend_from_slice(format!("${}\r\n", argument.len()).as_bytes());
        out.extend_from_slice(argument);
        out.extend_from_slice(CRLF);
    }
    out
}

/// One whole reply.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Decoded {
    pub reply: Reply,
    /// The reply did not fit the budget: this is its start, and the rest was not read.
    pub truncated: bool,
}

/// What the server sent is not RESP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProtocolError(pub String);

/// Reads replies out of a growing buffer.
pub(crate) struct Decoder {
    /// What replies may still take in memory.
    budget: usize,
    /// The aggregates the walk is inside of.
    frames: Vec<Frame>,
    text: Option<Text>,
    /// A value did not fit the budget.
    full: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Array,
    Set,
    Map,
    /// Attributes and pushes, which belong to no command: read and dropped.
    Aside,
}

struct Frame {
    shape: Shape,
    left: u64,
    items: Vec<Reply>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextKind {
    Bulk,
    Error,
    Verbatim,
}

/// A length-prefixed string being read.
struct Text {
    kind: TextKind,
    /// How many bytes are still to be read; a string the budget cuts is read only to the cut.
    left: u64,
    /// How many of its bytes are kept.
    cap: usize,
    cut: bool,
    bytes: Vec<u8>,
}

impl Decoder {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            frames: Vec::new(),
            text: None,
            full: false,
        }
    }

    /// The next whole reply in `input`, or `None` when it needs more bytes. A truncated reply is
    /// the last one: the rest of it is still on its way.
    pub fn decode(&mut self, input: &mut BytesMut) -> Result<Option<Decoded>, ProtocolError> {
        loop {
            let value = if self.text.is_some() {
                let Some(value) = self.read_text(input)? else {
                    return Ok(None);
                };
                Some(value)
            } else {
                let Some(line) = take_line(input)? else {
                    return Ok(None);
                };
                self.read_line(&line)?
            };
            let whole = value.and_then(|value| self.place(value));
            let whole = if self.full && self.text.is_none() {
                whole.or_else(|| self.close_all())
            } else {
                whole
            };
            if let Some(reply) = whole {
                return Ok(Some(Decoded {
                    reply,
                    truncated: self.full,
                }));
            }
        }
    }

    /// Reads one line. `None` when it opened a string or an aggregate, or did not fit.
    fn read_line(&mut self, line: &[u8]) -> Result<Option<Reply>, ProtocolError> {
        let (kind, rest) = line
            .split_first()
            .ok_or_else(|| ProtocolError("an empty line where a reply starts".to_owned()))?;
        let text = String::from_utf8_lossy(rest);
        let unread = || ProtocolError(format!("a reply starts with {}", shown(line)));
        let scalar = match kind {
            b'+' => Reply::Status(text.into_owned()),
            b'-' => Reply::Error(text.into_owned()),
            b':' => Reply::Integer(text.parse().map_err(|_| unread())?),
            b'_' => Reply::Null,
            b'#' => Reply::Boolean(match rest {
                b"t" => true,
                b"f" => false,
                _ => return Err(unread()),
            }),
            b',' => Reply::Double(text.parse().map_err(|_| unread())?),
            b'(' => Reply::BigNumber(text.into_owned()),
            b'$' | b'!' | b'=' | b'*' | b'~' | b'%' | b'|' | b'>' => {
                let count: i64 = text.parse().map_err(|_| unread())?;
                if count == -1 && matches!(kind, b'$' | b'*') {
                    Reply::Null
                } else {
                    let count = u64::try_from(count).map_err(|_| unread())?;
                    let shape = match kind {
                        b'$' => return Ok(self.open_text(TextKind::Bulk, count)),
                        b'!' => return Ok(self.open_text(TextKind::Error, count)),
                        b'=' => return Ok(self.open_text(TextKind::Verbatim, count)),
                        b'*' => Shape::Array,
                        b'~' => Shape::Set,
                        b'%' => Shape::Map,
                        _ => Shape::Aside,
                    };
                    let items = if matches!(kind, b'%' | b'|') {
                        count.checked_mul(2).ok_or_else(unread)?
                    } else {
                        count
                    };
                    return self.open_frame(shape, items);
                }
            }
            _ => return Err(unread()),
        };
        Ok(self.spend(line.len()).then_some(scalar))
    }

    fn open_frame(&mut self, shape: Shape, left: u64) -> Result<Option<Reply>, ProtocolError> {
        if self.frames.len() == MAX_DEPTH {
            return Err(ProtocolError(format!(
                "a reply nested more than {MAX_DEPTH} deep"
            )));
        }
        if shape != Shape::Aside && !self.spend(0) {
            return Ok(None);
        }
        let frame = Frame {
            shape,
            left,
            items: Vec::new(),
        };
        if left > 0 {
            self.frames.push(frame);
            return Ok(None);
        }
        Ok((shape != Shape::Aside).then(|| frame.close()))
    }

    /// Always `None`: the string's bytes are still to be read.
    fn open_text(&mut self, kind: TextKind, length: u64) -> Option<Reply> {
        if !self.spend(0) {
            return None;
        }
        let wanted = usize::try_from(length).unwrap_or(usize::MAX);
        let (cap, cut) = if self.in_aside() {
            (0, false)
        } else if kind == TextKind::Error {
            // Kept whatever the budget says: it is why the request fails.
            (wanted.min(MAX_LINE_BYTES), false)
        } else {
            let cap = wanted.min(self.budget);
            self.budget -= cap;
            (cap, cap < wanted)
        };
        self.full |= cut;
        self.text = Some(Text {
            kind,
            left: if cut { cap as u64 } else { length },
            cap,
            cut,
            bytes: Vec::new(),
        });
        None
    }

    fn read_text(&mut self, input: &mut BytesMut) -> Result<Option<Reply>, ProtocolError> {
        let Some(text) = &mut self.text else {
            return Ok(None);
        };
        let here = usize::try_from(text.left)
            .unwrap_or(usize::MAX)
            .min(input.len());
        let room = (text.cap - text.bytes.len()).min(here);
        text.bytes.extend_from_slice(&input[..room]);
        input.advance(here);
        text.left -= here as u64;
        if text.left > 0 || (!text.cut && input.len() < CRLF.len()) {
            return Ok(None);
        }
        if !text.cut {
            if !input.starts_with(CRLF) {
                return Err(ProtocolError(
                    "a string longer than the length it was sent with".to_owned(),
                ));
            }
            input.advance(CRLF.len());
        }
        let Some(Text {
            kind,
            cut,
            mut bytes,
            ..
        }) = self.text.take()
        else {
            return Ok(None);
        };
        if cut {
            trim_split_character(&mut bytes);
        }
        Ok(Some(match kind {
            TextKind::Bulk => Reply::Bulk(bytes),
            TextKind::Error => Reply::Error(String::from_utf8_lossy(&bytes).into_owned()),
            TextKind::Verbatim => {
                let body = bytes.split_off(bytes.len().min(VERBATIM_PREFIX));
                bytes.pop();
                Reply::Verbatim {
                    format: String::from_utf8_lossy(&bytes).into_owned(),
                    text: body,
                }
            }
        }))
    }

    /// Puts a finished value where it belongs; the reply once its outermost value is whole.
    fn place(&mut self, mut value: Reply) -> Option<Reply> {
        let dropped = self.in_aside();
        loop {
            let Some(frame) = self.frames.last_mut() else {
                return Some(value);
            };
            if !dropped {
                frame.items.push(value);
            }
            frame.left -= 1;
            if frame.left > 0 {
                return None;
            }
            let frame = self.frames.pop()?;
            if frame.shape == Shape::Aside {
                return None;
            }
            value = frame.close();
        }
    }

    /// The reply as far as it was read, once the budget is spent.
    fn close_all(&mut self) -> Option<Reply> {
        let mut inner: Option<Reply> = None;
        while let Some(mut frame) = self.frames.pop() {
            frame.items.extend(inner);
            inner = Some(frame.close());
        }
        inner
    }

    /// Takes the value starting here from the budget; `false` when it does not fit. An outermost
    /// value always does, and one that is dropped costs nothing.
    fn spend(&mut self, bytes: usize) -> bool {
        if self.in_aside() {
            return true;
        }
        let cost = size_of::<Reply>() + bytes;
        if self.frames.is_empty() {
            self.budget = self.budget.saturating_sub(cost);
            return true;
        }
        match self.budget.checked_sub(cost) {
            Some(left) => self.budget = left,
            None => self.full = true,
        }
        !self.full
    }

    fn in_aside(&self) -> bool {
        self.frames.iter().any(|frame| frame.shape == Shape::Aside)
    }
}

impl Frame {
    fn close(self) -> Reply {
        match self.shape {
            Shape::Set => Reply::Set(self.items),
            Shape::Map => {
                let mut items = self.items.into_iter();
                // A key whose value did not fit goes with it.
                Reply::Map(std::iter::from_fn(|| items.next().zip(items.next())).collect())
            }
            Shape::Array | Shape::Aside => Reply::Array(self.items),
        }
    }
}

/// The next line without its ending, or `None` when it has not all arrived.
fn take_line(input: &mut BytesMut) -> Result<Option<BytesMut>, ProtocolError> {
    let window = &input[..input.len().min(MAX_LINE_BYTES)];
    match window.windows(CRLF.len()).position(|pair| pair == CRLF) {
        Some(end) => {
            let line = input.split_to(end);
            input.advance(CRLF.len());
            Ok(Some(line))
        }
        None if input.len() >= MAX_LINE_BYTES => Err(ProtocolError(format!(
            "a line longer than {MAX_LINE_BYTES} bytes, starting with {}",
            shown(input)
        ))),
        None => Ok(None),
    }
}

/// Drops a character the cut went through, so cut text is still text.
fn trim_split_character(bytes: &mut Vec<u8>) {
    if let Err(error) = std::str::from_utf8(bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
}

/// The start of what the server sent, for an error.
fn shown(bytes: &[u8]) -> String {
    const SHOWN_BYTES: usize = 32;
    format!(
        "\"{}\"",
        bytes[..bytes.len().min(SHOWN_BYTES)].escape_ascii()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOMY: usize = 1 << 20;

    fn all(bytes: &[u8], budget: usize) -> Vec<Decoded> {
        let mut decoder = Decoder::new(budget);
        let mut input = BytesMut::from(bytes);
        let mut out = Vec::new();
        while let Some(decoded) = decoder.decode(&mut input).unwrap() {
            out.push(decoded);
        }
        assert!(input.is_empty(), "left {input:?}");
        out
    }

    fn one(bytes: &str) -> Reply {
        let mut replies = all(bytes.as_bytes(), ROOMY);
        assert_eq!(replies.len(), 1, "{bytes}");
        replies.remove(0).reply
    }

    fn bulk(text: &str) -> Reply {
        Reply::Bulk(text.as_bytes().to_vec())
    }

    #[test]
    fn given_a_command_when_encoded_then_each_argument_carries_its_length() {
        assert_eq!(
            encode(&[b"SET".to_vec(), b"k".to_vec(), "é\r\n".as_bytes().to_vec()]),
            "*3\r\n$3\r\nSET\r\n$1\r\nk\r\n$4\r\né\r\n\r\n".as_bytes()
        );
    }

    #[test]
    fn given_every_kind_when_decoded_then_its_type_is_kept() {
        for (bytes, reply) in [
            ("+OK\r\n", Reply::Status("OK".into())),
            ("-ERR no\r\n", Reply::Error("ERR no".into())),
            ("!6\r\nERR no\r\n", Reply::Error("ERR no".into())),
            (":-42\r\n", Reply::Integer(-42)),
            ("$5\r\na\r\nbc\r\n", bulk("a\r\nbc")),
            ("$0\r\n\r\n", bulk("")),
            ("$-1\r\n", Reply::Null),
            ("*-1\r\n", Reply::Null),
            ("_\r\n", Reply::Null),
            ("*0\r\n", Reply::Array(vec![])),
            ("#t\r\n", Reply::Boolean(true)),
            (",1.25\r\n", Reply::Double(1.25)),
            (",-inf\r\n", Reply::Double(f64::NEG_INFINITY)),
            (
                "(123456789012345678901\r\n",
                Reply::BigNumber("123456789012345678901".into()),
            ),
            (
                "=6\r\ntxt:hi\r\n",
                Reply::Verbatim {
                    format: "txt".into(),
                    text: b"hi".to_vec(),
                },
            ),
            (
                "~2\r\n:1\r\n:2\r\n",
                Reply::Set(vec![Reply::Integer(1), Reply::Integer(2)]),
            ),
            (
                "%2\r\n$1\r\na\r\n*2\r\n:1\r\n*0\r\n$1\r\nb\r\n_\r\n",
                Reply::Map(vec![
                    (
                        bulk("a"),
                        Reply::Array(vec![Reply::Integer(1), Reply::Array(vec![])]),
                    ),
                    (bulk("b"), Reply::Null),
                ]),
            ),
        ] {
            assert_eq!(one(bytes), reply, "{bytes}");
        }
    }

    #[test]
    fn given_bytes_one_at_a_time_when_decoded_then_the_replies_are_the_same() {
        let bytes = b"*3\r\n$3\r\nfoo\r\n%1\r\n+k\r\n$2\r\n\r\n\r\n-ERR x\r\n:7\r\n";
        let whole = all(bytes, ROOMY);
        let mut decoder = Decoder::new(ROOMY);
        let mut input = BytesMut::new();
        let mut out = Vec::new();
        for byte in bytes {
            input.extend_from_slice(&[*byte]);
            out.extend(decoder.decode(&mut input).unwrap());
        }
        assert_eq!(out, whole);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn given_attributes_and_pushes_when_decoded_then_they_are_no_reply() {
        let bytes = "|1\r\n+ttl\r\n:3\r\n>2\r\n+invalidate\r\n-ERR aside\r\n*2\r\n|0\r\n:1\r\n|1\r\n+a\r\n*1\r\n:9\r\n:2\r\n";
        assert_eq!(
            all(bytes.as_bytes(), ROOMY),
            [Decoded {
                reply: Reply::Array(vec![Reply::Integer(1), Reply::Integer(2)]),
                truncated: false,
            }]
        );
    }

    /// The reply cut out of `bytes`, of which the end was never sent.
    fn cut(bytes: &str, budget: usize) -> Reply {
        let decoded = Decoder::new(budget)
            .decode(&mut BytesMut::from(bytes.as_bytes()))
            .unwrap()
            .expect("a cut reply waits for nothing");
        assert!(decoded.truncated);
        decoded.reply
    }

    #[test]
    fn given_a_string_past_the_budget_when_decoded_then_it_is_cut_at_a_character() {
        let bytes = format!("$2000000\r\n{}", "é".repeat(6));
        assert_eq!(cut(&bytes, size_of::<Reply>() + 11), bulk(&"é".repeat(5)));
    }

    #[test]
    fn given_bytes_that_end_like_a_split_character_when_whole_then_none_is_dropped() {
        assert_eq!(
            all(b"$2\r\na\xc3\r\n", ROOMY)[0].reply,
            Reply::Bulk(b"a\xc3".to_vec())
        );
    }

    #[test]
    fn given_an_array_past_the_budget_when_decoded_then_its_start_is_kept_and_reading_stops() {
        let mut bytes = "*1000000\r\n".to_owned();
        for index in 0..20 {
            bytes.push_str(&format!("$4\r\n{index:04}\r\n"));
        }
        let Reply::Array(items) = cut(&bytes, 10 * size_of::<Reply>()) else {
            panic!("not an array");
        };
        assert!((5..10).contains(&items.len()), "{}", items.len());
        assert_eq!(items[0], bulk("0000"));
    }

    #[test]
    fn given_a_map_past_the_budget_when_decoded_then_no_key_is_left_without_its_value() {
        let bytes = "%3\r\n+a\r\n*2\r\n:1\r\n:2\r\n+b\r\n:3\r\n";
        // Room for the map, a, its list of two, and b.
        assert_eq!(
            cut(bytes, 6 * size_of::<Reply>() + 10),
            Reply::Map(vec![(
                Reply::Status("a".into()),
                Reply::Array(vec![Reply::Integer(1), Reply::Integer(2)])
            )])
        );
    }

    #[test]
    fn given_a_count_no_memory_holds_when_decoded_then_nothing_is_allocated_for_it() {
        for bytes in [
            "*9223372036854775807\r\n:1\r\n",
            "%9223372036854775807\r\n+a\r\n",
            "$9223372036854775807\r\nabc",
        ] {
            let mut input = BytesMut::from(bytes.as_bytes());
            assert_eq!(Decoder::new(ROOMY).decode(&mut input).unwrap(), None);
        }
    }

    #[test]
    fn given_bytes_that_are_not_resp_when_decoded_then_the_error_shows_their_start() {
        for (bytes, words) in [
            ("HTTP/1.1 400 Bad Request\r\n", "\"HTTP/1.1 400"),
            ("$?\r\n", "\"$?\""),
            (":x\r\n", "\":x\""),
            ("$-2\r\n", "\"$-2\""),
            ("$1\r\nabc\r\n", "longer than the length"),
            ("\r\n", "empty line"),
        ] {
            let mut decoder = Decoder::new(ROOMY);
            let error = decoder
                .decode(&mut BytesMut::from(bytes.as_bytes()))
                .expect_err(bytes);
            assert!(error.0.contains(words), "{bytes}: {}", error.0);
        }
        let deep = "*1\r\n".repeat(MAX_DEPTH + 1);
        let error = Decoder::new(ROOMY)
            .decode(&mut BytesMut::from(deep.as_bytes()))
            .unwrap_err();
        assert!(error.0.contains("nested"));
        let long = "+".repeat(MAX_LINE_BYTES + 1);
        assert!(
            Decoder::new(ROOMY)
                .decode(&mut BytesMut::from(long.as_bytes()))
                .is_err()
        );
    }
}
