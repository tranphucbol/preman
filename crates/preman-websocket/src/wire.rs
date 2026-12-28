//! The connection under the frames. It holds back two things tungstenite would lose: what is still
//! to read once a write failed, and a close code tungstenite does not take.

use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use preman_http::invoke::Io;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// A server's close frame: this byte, the payload's length, the payload.
const CLOSE_FRAME: u8 = 0x88;
const FRAME_HEAD: usize = 2;
const CODE: usize = 2;
/// The most a close frame may carry, its code included.
const CLOSE_PAYLOAD: usize = 125;
const TAIL: usize = FRAME_HEAD + CLOSE_PAYLOAD;
/// What tungstenite reports instead of a close code it does not take.
const REPLACED_CODE: u16 = 1002;
const REPLACED_REASON: &str = "Protocol violation";

/// Whether a server's close may be tungstenite's own words instead of the server's.
pub(crate) fn may_be_replaced(code: u16, reason: &str) -> bool {
    code == REPLACED_CODE && reason == REPLACED_REASON
}

pub(crate) struct Wire {
    io: Box<dyn Io>,
    /// The first write that failed. From then on writes are thrown away and say they worked:
    /// tungstenite answers a ping before it reads, and an error there would hide everything the
    /// server said before it left.
    write_error: Option<String>,
    /// The last bytes read.
    tail: VecDeque<u8>,
}

impl Wire {
    pub(crate) fn new(io: Box<dyn Io>, already_read: &[u8]) -> Self {
        let mut wire = Self {
            io,
            write_error: None,
            tail: VecDeque::with_capacity(TAIL),
        };
        wire.remember(already_read);
        wire
    }

    pub(crate) fn write_error(&self) -> Option<&str> {
        self.write_error.as_deref()
    }

    pub(crate) fn fail(&mut self, error: String) {
        self.write_error.get_or_insert(error);
    }

    fn remember(&mut self, bytes: &[u8]) {
        let kept = &bytes[bytes.len().saturating_sub(TAIL)..];
        let surplus = (self.tail.len() + kept.len()).saturating_sub(TAIL);
        self.tail.drain(..surplus);
        self.tail.extend(kept);
    }

    /// The code and reason of the close frame that was read last, when it is one tungstenite reports
    /// as [`may_be_replaced`]. `None` when the bytes do not say: more came after the frame, or they
    /// can be read as two frames.
    pub(crate) fn last_close(&self) -> Option<(u16, String)> {
        let tail: Vec<u8> = self.tail.iter().copied().collect();
        let mut found = (0..tail.len()).filter_map(|start| close_at_the_end(&tail[start..]));
        let close = found.next()?;
        found.next().is_none().then_some(close)
    }

    /// A write's outcome, with a failure kept and `whole` given in its place.
    fn swallow<T>(&mut self, outcome: io::Result<T>, whole: T) -> Poll<io::Result<T>> {
        Poll::Ready(Ok(outcome.unwrap_or_else(|error| {
            self.fail(error.to_string());
            whole
        })))
    }
}

fn close_at_the_end(bytes: &[u8]) -> Option<(u16, String)> {
    let (&[first, length], payload) = bytes.split_first_chunk::<FRAME_HEAD>()?;
    if first != CLOSE_FRAME || usize::from(length) != payload.len() {
        return None;
    }
    let (code, reason) = payload.split_first_chunk::<CODE>()?;
    let code = u16::from_be_bytes(*code);
    let reason = std::str::from_utf8(reason).ok()?;
    (!CloseCode::from(code).is_allowed() || may_be_replaced(code, reason))
        .then(|| (code, reason.to_owned()))
}

impl AsyncRead for Wire {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let wire = self.get_mut();
        let before = buffer.filled().len();
        ready!(Pin::new(&mut wire.io).poll_read(cx, buffer))?;
        wire.remember(&buffer.filled()[before..]);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Wire {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let wire = self.get_mut();
        if wire.write_error.is_some() {
            return Poll::Ready(Ok(bytes.len()));
        }
        let written = ready!(Pin::new(&mut wire.io).poll_write(cx, bytes));
        wire.swallow(written, bytes.len())
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let wire = self.get_mut();
        if wire.write_error.is_some() {
            return Poll::Ready(Ok(()));
        }
        let flushed = ready!(Pin::new(&mut wire.io).poll_flush(cx));
        wire.swallow(flushed, ())
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let wire = self.get_mut();
        if wire.write_error.is_some() {
            return Poll::Ready(Ok(()));
        }
        let shut = ready!(Pin::new(&mut wire.io).poll_shutdown(cx));
        wire.swallow(shut, ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8]) -> Option<(u16, String)> {
        Wire::new(Box::new(tokio::io::empty()), bytes).last_close()
    }

    fn close(code: u16, reason: &str) -> Vec<u8> {
        let length = (CODE + reason.len()) as u8;
        [
            &[CLOSE_FRAME, length],
            code.to_be_bytes().as_slice(),
            reason.as_bytes(),
        ]
        .concat()
    }

    #[test]
    fn given_a_close_frame_last_when_asked_then_its_code_is_known_only_when_it_was_replaced() {
        let long = "x".repeat(CLOSE_PAYLOAD - CODE);
        for (code, reason) in [
            (1014, "bad gateway"),
            (5000, ""),
            (1014, long.as_str()),
            (1002, REPLACED_REASON),
        ] {
            let bytes = [vec![b'a'; 300], close(code, reason)].concat();
            assert_eq!(read(&bytes), Some((code, reason.to_owned())));
        }
        assert_eq!(read(&close(4000, "ours")), None);
        assert_eq!(read(&[close(1014, ""), vec![0]].concat()), None);
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn given_bytes_that_are_two_close_frames_when_asked_then_none_is_picked() {
        let inner = close(1014, "");
        let outer = [&[CLOSE_FRAME, 6, 0x13, 0x88], inner.as_slice()].concat();

        // The inner frame's first byte is not UTF-8 on its own, so only the inner one is a frame.
        assert_eq!(read(&outer), Some((1014, String::new())));

        // "Ј" ends in the byte a close frame starts with, and U+0004 is what is left after it.
        let reason = "\u{0408}\u{0004}\u{0003}\u{0001}ab";
        let nested = close(1014, reason);
        assert_eq!(read(&nested), None);
    }
}
