//! WebSocket for preman (record 152), without a file or a script in sight.
//!
//! [`content`] turns a saved message into what goes on the wire, [`handshake`] opens the connection
//! through `preman-http` and judges the server's answer, and [`session`] sends and reads on it until
//! a limit, the server or a cancel ends it. The frames themselves are tungstenite's.

pub mod content;
pub mod handshake;
pub mod session;
mod wire;
