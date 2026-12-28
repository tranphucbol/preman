//! Every YAML file of a workspace: its name for a person, where it lives, its fields, an example
//! and its JSON Schema (record 151).
//!
//! The fields are the trees `preman_workspace::schemas` checks the files with, so a schema cannot
//! ask for something else than the reader. This crate only adds what is above one tree: which
//! files there are, and which tree a `$kind` or a connection's `kind` picks.

mod examples;
pub mod json;
pub mod words;

use preman_workspace::schemas::{
    ENVIRONMENT, GROUP_DEFINITION, GRPC_REQUEST, HTTP_EXAMPLE, HTTP_REQUEST, KAFKA_CONNECTION,
    KAFKA_REQUEST, MOCK_MANIFEST, OTHER_REQUEST, PREMAN_CONFIG, REDIS_CONNECTION, REDIS_REQUEST,
    RESOURCES_FILE, SQL_CONNECTION, SQL_REQUEST, UNKNOWN_CONNECTION, WEBSOCKET_MESSAGE,
    WEBSOCKET_REQUEST,
};
use preman_yaml::check::Schema;

const REQUEST_PATH: &str = "postman/collections/*/**/*.request.yaml";

/// One type of file.
#[derive(Debug)]
pub struct FileType {
    /// What a person calls it: `http`.
    pub name: &'static str,
    /// What the file holds, in a few words.
    pub about: &'static str,
    /// Where such a file is, from the workspace root: a glob an editor can use too. `**` may be
    /// no folder at all, and preman finds the file in every place that fits; an example only beside
    /// its request, and a message where its request's `messages` says, which is this folder by habit.
    pub path: &'static str,
    pub shape: Shape,
    /// A whole file, small enough to read at a glance.
    pub example: &'static str,
}

#[derive(Debug)]
pub enum Shape {
    One(&'static Schema),
    /// A field of the file picks the tree.
    Pick(&'static Pick),
    /// A map of names, each entry with the tree one of its fields picks.
    Entries(&'static Pick),
}

/// Trees of which a field's text picks one.
#[derive(Debug)]
pub struct Pick {
    pub key: &'static str,
    pub about: &'static str,
    pub cases: &'static [(&'static str, &'static Schema)],
    /// The case of a file without the field; without one the field is required.
    pub absent: Option<&'static str>,
    /// What still holds for a text that is no case.
    pub other: &'static Schema,
}

pub static REQUEST_KINDS: Pick = Pick {
    key: "$kind",
    about: "What the file is.",
    cases: &[
        ("http-request", &HTTP_REQUEST),
        ("grpc-request", &GRPC_REQUEST),
        ("kafka-request", &KAFKA_REQUEST),
        ("sql-request", &SQL_REQUEST),
        ("redis-request", &REDIS_REQUEST),
        ("websocket-request", &WEBSOCKET_REQUEST),
    ],
    absent: None,
    other: &OTHER_REQUEST,
};

pub static CONNECTION_KINDS: Pick = Pick {
    key: "kind",
    about: "What it reaches: sql, kafka or redis. Left out: sql.",
    cases: &[
        ("sql", &SQL_CONNECTION),
        ("kafka", &KAFKA_CONNECTION),
        ("redis", &REDIS_CONNECTION),
    ],
    absent: Some("sql"),
    other: &UNKNOWN_CONNECTION,
};

/// The file types, in the order a person reads them.
pub static FILE_TYPES: [FileType; 14] = [
    FileType {
        name: "http",
        about: "an HTTP request",
        path: REQUEST_PATH,
        shape: Shape::One(&HTTP_REQUEST),
        example: examples::HTTP,
    },
    FileType {
        name: "grpc",
        about: "a gRPC call, unary or streaming",
        path: REQUEST_PATH,
        shape: Shape::One(&GRPC_REQUEST),
        example: examples::GRPC,
    },
    FileType {
        name: "kafka",
        about: "write to, or read from, Kafka topics",
        path: REQUEST_PATH,
        shape: Shape::One(&KAFKA_REQUEST),
        example: examples::KAFKA,
    },
    FileType {
        name: "sql",
        about: "a database query",
        path: REQUEST_PATH,
        shape: Shape::One(&SQL_REQUEST),
        example: examples::SQL,
    },
    FileType {
        name: "redis",
        about: "one Redis command",
        path: REQUEST_PATH,
        shape: Shape::One(&REDIS_REQUEST),
        example: examples::REDIS,
    },
    FileType {
        name: "websocket",
        about: "a WebSocket connection and what a run does with it",
        path: REQUEST_PATH,
        shape: Shape::One(&WEBSOCKET_REQUEST),
        example: examples::WEBSOCKET,
    },
    FileType {
        name: "websocket-message",
        about: "a message a WebSocket request can send, in the folder its messages field names",
        path: "postman/collections/*/**/.resources/*.resources/messages/*.message.yaml",
        shape: Shape::One(&WEBSOCKET_MESSAGE),
        example: examples::WEBSOCKET_MESSAGE,
    },
    FileType {
        name: "collection",
        about: "a collection or folder",
        path: "postman/collections/*/**/.resources/definition.yaml",
        shape: Shape::One(&GROUP_DEFINITION),
        example: examples::COLLECTION,
    },
    FileType {
        name: "example",
        about: "a saved response of the request file its *.resources folder is named after; a mock can answer with it",
        path: "postman/collections/*/**/.resources/*.resources/examples/*.example.yaml",
        shape: Shape::One(&HTTP_EXAMPLE),
        example: examples::EXAMPLE,
    },
    FileType {
        name: "environment",
        about: "variables; postman/globals/workspace.globals.yaml has the same fields",
        path: "postman/environments/*.environment.yaml",
        shape: Shape::One(&ENVIRONMENT),
        example: examples::ENVIRONMENT,
    },
    FileType {
        name: "mock",
        about: "a mock written in JavaScript",
        path: "postman/mocks/*/config.yaml",
        shape: Shape::One(&MOCK_MANIFEST),
        example: examples::MOCK,
    },
    FileType {
        name: "resources",
        about: "the .proto files requests use",
        path: ".postman/resources.yaml",
        shape: Shape::One(&RESOURCES_FILE),
        example: examples::RESOURCES,
    },
    FileType {
        name: "connections",
        about: "saved databases, clusters and servers",
        path: ".postman/connections.yaml",
        shape: Shape::Entries(&CONNECTION_KINDS),
        example: examples::CONNECTIONS,
    },
    FileType {
        name: "preman",
        about: "preman's own settings",
        path: ".postman/preman.yaml",
        shape: Shape::One(&PREMAN_CONFIG),
        example: examples::PREMAN,
    },
];

/// Every kind of request in one, for an editor, which picks a schema by the file's name alone.
pub static REQUEST: FileType = FileType {
    name: "request",
    about: "a request of any kind",
    path: REQUEST_PATH,
    shape: Shape::Pick(&REQUEST_KINDS),
    example: examples::HTTP,
};
