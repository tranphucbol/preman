//! Frames as RFC 6455 section 5 draws them: written plain, read masked.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt};

pub(crate) const CONTINUATION: u8 = 0x0;
pub(crate) const TEXT: u8 = 0x1;
pub(crate) const BINARY: u8 = 0x2;
pub(crate) const CLOSE: u8 = 0x8;
pub(crate) const PING: u8 = 0x9;
pub(crate) const PONG: u8 = 0xa;
/// The bits of the first byte.
pub(crate) const FINAL: u8 = 0x80;
pub(crate) const RESERVED: u8 = 0x40;
const OPCODE: u8 = 0x0f;
/// The bits of the second byte.
const MASKED: u8 = 0x80;
const LENGTH: u8 = 0x7f;
/// The lengths that say the real one follows, in two bytes or in eight.
const IN_TWO_BYTES: u8 = 126;
const IN_EIGHT_BYTES: u8 = 127;

pub(crate) struct Frame {
    pub opcode: u8,
    pub payload: Vec<u8>,
}

/// One frame whose first byte is `first`: the opcode with its bits.
pub(crate) fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![first];
    let length = payload.len();
    if length < usize::from(IN_TWO_BYTES) {
        bytes.push(length as u8);
    } else if let Ok(length) = u16::try_from(length) {
        bytes.push(IN_TWO_BYTES);
        bytes.extend(length.to_be_bytes());
    } else {
        bytes.push(IN_EIGHT_BYTES);
        bytes.extend((length as u64).to_be_bytes());
    }
    bytes.extend(payload);
    bytes
}

/// The next frame, or `None` once the client hung up. A frame that is not masked, or is a piece of a
/// message, is an error: preman sends neither.
pub(crate) async fn read_frame(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Frame>> {
    let first = match from.read_u8().await {
        Ok(first) => first,
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    };
    let second = from.read_u8().await?;
    if first & !OPCODE != FINAL || second & MASKED == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a client's frame is whole and masked",
        ));
    }
    let length = match second & LENGTH {
        IN_TWO_BYTES => u64::from(from.read_u16().await?),
        IN_EIGHT_BYTES => from.read_u64().await?,
        length => u64::from(length),
    };
    let mut mask = [0; 4];
    from.read_exact(&mut mask).await?;
    let mut payload = vec![0; length as usize];
    from.read_exact(&mut payload).await?;
    for (at, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask[at % mask.len()];
    }
    Ok(Some(Frame {
        opcode: first & OPCODE,
        payload,
    }))
}
