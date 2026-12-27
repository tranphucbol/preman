//! The Rust port of `packages/core/src/workspace/`: finding a Postman filesystem workspace and
//! reading it the way Postman does.
//!
//! - [`discover`]: the workspace a directory belongs to, and its `.postman/preman.yaml`.
//! - [`collections`], [`definitions`], [`request_file`]: the request tree in Postman's run order,
//!   each collection's and folder's definition, and a request file checked against its schema.
//! - [`environments`]: shared and personal environments and globals, and writing values back.
//! - [`resources`], [`links`]: `.postman/resources.yaml`, declared specs and their include dirs,
//!   and the shared proto root with its symlinks (ADR 038).
//! - [`connections`]: the databases and Kafka clusters of `.postman/connections.yaml`.
//! - [`kafka_cluster`]: the connection a Kafka request names, or the cluster it holds itself.
//! - [`examples`]: a request's saved examples, the `http-example` files a mock answers with.
//! - [`messages`]: a WebSocket request's saved messages, one `websocket-message` file each.
//! - [`mocks`]: Postman's code mocks, a manifest and a script per scenario under `postman/mocks`.
//! - [`files`]: a file a request names, kept inside the workspace, and inherited auth.
//! - [`atomic`]: the sibling-temp-file write every file preman changes goes through.
//! - [`paths`], [`path`], [`text`], [`schemas`], [`js`]: where things live, `node:path` on posix,
//!   the JS string and sort behaviour the port reproduces, and the zod schemas as check trees.
//!
//! Errors are `PremanError`s carrying the TypeScript's message, details and exit code.

pub mod atomic;
pub mod collections;
mod connection_entry;
pub mod connections;
pub mod definitions;
pub mod discover;
pub mod environments;
pub mod examples;
pub mod files;
pub mod js;
pub mod kafka_cluster;
pub mod limits;
pub mod links;
pub mod messages;
pub mod mocks;
pub mod path;
pub mod paths;
pub mod request_file;
pub mod resources;
pub mod schemas;
mod splice;
pub mod text;
