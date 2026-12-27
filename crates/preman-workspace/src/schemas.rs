//! Port of `schemas.ts`: the zod schemas as `preman_yaml::check` trees, field for field and in
//! the same order, because zod reports issues in shape order (ADR-013).
//!
//! Each field also says in a sentence what it is for, which `preman schema` shows (record 151). A
//! sentence states what the code that reads the field does with it, and a field nothing reads is
//! marked `unread` and says so. The sentence leaves out what the tree already holds: whether the
//! field is required, its closed values and its default.

use preman_yaml::check::{
    Default::{EmptyArray, Str as DefaultStr},
    Field,
    Schema::{self, Array, Bool, Enum, Literal, Null, Num, Object, Record, Str, Union, Unknown},
    default, field, optional,
};

const FILE_KIND: &str = "What the file is.";
const NOTES: &str = "Notes for people. No run reads it.";
const POSTMAN_ID: &str = "Postman's id. Kept, not read.";
const REQUEST_NAME: &str = "Shown name.";
const REQUEST_ORDER: &str = "Place in its folder, low first. Without one it comes last, by name.";
const REQUEST_SCRIPTS: &str =
    "Run around the request, after the scripts of its collection and folders.";
const REQUEST_AUTH: &str = "Login. Default: the nearest folder's, then the collection's.";
const SCRIPT_LANGUAGE: &str = "Kept, not read: every script is JavaScript.";
const SCRIPT_CODE: &str = "JavaScript, with pm. An empty script is skipped.";
const SAVED_CONNECTION: &str =
    "Name of a saved connection in .postman/connections.yaml. {{variables}} allowed.";

pub static RESOURCES_FILE: Schema = Object(&[
    optional(
        "workspace",
        Object(&[optional("id", Str).about("The Postman workspace's id. Shown, used by no run.")]),
    )
    .about("The Postman workspace these files belong to."),
    optional(
        "localResources",
        Object(&[
            optional("specs", Array(&Str)).about(
                "The .proto files gRPC requests use, by path from .postman/. Other files are ignored.",
            ),
            optional("collections", Array(&Str))
                .about("Kept for Postman, not read: preman finds collections by itself.")
                .unread(),
            optional("environments", Array(&Str))
                .about("Kept for Postman, not read: preman finds environments by itself.")
                .unread(),
        ]),
    )
    .about("Files of this checkout."),
    optional("cloudResources", Unknown).about(
        "Postman's cloud ids, by the path of the local file. Flows find requests and flows through them.",
    ),
]);

pub static PREMAN_CONFIG: Schema = Object(&[
    optional(
        "tls",
        Object(&[
            optional("extraCaCerts", Str)
                .about("PEM file to trust beside the usual roots. Path from .postman/."),
            optional("clientCert", Str)
                .about("PEM file of the client certificate. Path from .postman/."),
            optional("clientKey", Str)
                .about("PEM file of its private key. Default: the clientCert file, but MySQL, MariaDB and TiDB need this one."),
            optional("clientPassphrase", Str).about("Passphrase of an encrypted private key. MySQL, MariaDB and TiDB do not use it."),
            optional("insecure", Bool).about("true: the server's certificate is not checked."),
        ]),
    )
    .about("Certificates for every request that uses TLS. A --ssl-* option wins over them."),
    optional("safeEval", Bool)
        .about("true: scripts may call eval, as with --safe-eval. Default: false."),
    optional(
        "protos",
        Object(&[optional("includeDirs", Array(&Str))
            .about("Folders to look up .proto imports in, by path from .postman/.")]),
    )
    .about("How .proto files are loaded."),
    // preman's own, not zod's: the flow settings a workspace and each of its flows keep (record 115).
    optional(
        "flows",
        Object(&[
            optional("scriptsModifyEnvVars", Bool).about(
                "Whether scripts of a flow's requests may change the environment. Default: true.",
            ),
            optional(
                "files",
                Record(&Object(&[optional("scriptsModifyEnvVars", Bool).about(
                    "The same for this flow. A Request block's own setting wins.",
                )])),
            )
            .about("Settings of one flow, by its path: postman/flows/<name>.flow."),
        ]),
    )
    .about("Settings of the workspace's flows."),
]);

/// The events a request's script may name, Postman's name first and then the others preman takes.
/// Any case is read. The names a run knows are `preman_scripts::chain`'s; a test holds them equal.
static HTTP_EVENTS: [&str; 8] = [
    "beforeRequest",
    "afterResponse",
    "prerequest",
    "pre-request",
    "beforeInvoke",
    "test",
    "postresponse",
    "post-response",
];
static GRPC_EVENTS: [&str; 9] = [
    "beforeInvoke",
    "onMessage",
    "afterResponse",
    "beforeRequest",
    "prerequest",
    "pre-request",
    "test",
    "postresponse",
    "post-response",
];
static KAFKA_EVENTS: [&str; 13] = [
    "beforeProduce",
    "afterProduce",
    "beforeConsume",
    "afterConsume",
    "onIncomingMessage",
    "beforeRequest",
    "afterResponse",
    "prerequest",
    "pre-request",
    "beforeInvoke",
    "test",
    "postresponse",
    "post-response",
];
/// A WebSocket request runs the first before its handshake, the second for each message.
static WEBSOCKET_EVENTS: [&str; 9] = [
    "beforeRequest",
    "onMessage",
    "afterResponse",
    "prerequest",
    "pre-request",
    "beforeInvoke",
    "test",
    "postresponse",
    "post-response",
];
/// What a collection or folder writes: the same events, each for one protocol.
static GROUP_EVENTS: [&str; 16] = [
    "http:beforeRequest",
    "http:afterResponse",
    "grpc:beforeInvoke",
    "grpc:onMessage",
    "grpc:afterResponse",
    "kafka:beforeProduce",
    "kafka:afterProduce",
    "kafka:beforeConsume",
    "kafka:afterConsume",
    "sql:beforeRequest",
    "sql:afterResponse",
    "redis:beforeRequest",
    "redis:afterResponse",
    "websocket:beforeRequest",
    "websocket:onMessage",
    "websocket:afterResponse",
];

/// `scriptSchema`, with the events and the sentence of the file that holds it.
macro_rules! script {
    ($about:expr, $events:expr) => {
        Object(&[
            field("type", Str).about($about).values($events),
            optional("language", Str).about(SCRIPT_LANGUAGE).unread(),
            optional("code", Str).about(SCRIPT_CODE),
        ])
    };
}

static SCRIPT: Schema = script!(
    "When it runs: beforeRequest or afterResponse.",
    &HTTP_EVENTS
);
static GRPC_SCRIPT: Schema = script!(
    "When it runs: beforeInvoke, onMessage for each message received, once for a unary call, or afterResponse.",
    &GRPC_EVENTS
);
static KAFKA_SCRIPT: Schema = script!(
    "When it runs: beforeProduce, afterProduce, beforeConsume or afterConsume. onIncomingMessage never runs.",
    &KAFKA_EVENTS
);
static WEBSOCKET_SCRIPT: Schema = script!(
    "When it runs: beforeRequest, onMessage for each message received, or afterResponse at the end.",
    &WEBSOCKET_EVENTS
);
static GROUP_SCRIPT: Schema = script!(
    "When it runs, for one protocol: http:beforeRequest. Without the protocol it never runs.",
    &GROUP_EVENTS
);

static AUTH_CREDENTIAL_ROW: Schema = Object(&[
    field("key", Str).about("Name of the credential, such as token."),
    field("value", Unknown).about("Its value. {{variables}} allowed."),
]);

/// `authSchema`, with the types, the sentences and the credentials of the file that holds it.
macro_rules! auth {
    ($about:expr, $types:expr, $credentials:expr, $known:expr) => {
        &[
            field("type", Str).about($about).values($types),
            optional(
                "credentials",
                Union(&[Record(&Unknown), Array(&AUTH_CREDENTIAL_ROW)]),
            )
            .about($credentials)
            .known($known),
        ]
    };
}

static AUTH_FIELDS: &[Field] = auth!(
    "noauth, bearer, basic or apikey. Another type is an error.",
    &["noauth", "bearer", "basic", "apikey"],
    "bearer: token. basic: username and password. apikey: key, value and in.",
    &[
        optional("token", Str).about("bearer: the token."),
        optional("username", Str).about("basic: the user."),
        optional("password", Str).about("basic: the password."),
        optional("key", Str).about("apikey: name of the header or query parameter."),
        optional("value", Str).about("apikey: what it holds."),
        optional("in", Str)
            .about("apikey: header, or query for HTTP. Default: header.")
            .values(&["header", "query"]),
    ]
);

static KAFKA_AUTH: &[Field] = auth!(
    "noauth, sasl, or inherit for the folder's. Another type is an error.",
    &["noauth", "sasl", "inherit"],
    "sasl: mechanism, username and password.",
    &[
        optional("mechanism", Str)
            .about("plain, scram-sha-256 or scram-sha-512. Default: plain.")
            .values(&["plain", "scram-sha-256", "scram-sha-512"]),
        optional("username", Str).about("The user. sasl needs one."),
        optional("password", Str).about("The password."),
    ]
);

static GROUP_AUTH: &[Field] = auth!(
    "noauth, bearer, basic or apikey; sasl for Kafka requests.",
    &["noauth", "bearer", "basic", "apikey", "sasl"],
    "bearer: token. basic: username and password. apikey: key, value and in. sasl: mechanism, username and password.",
    &[
        optional("token", Str).about("bearer: the token."),
        optional("username", Str).about("basic and sasl: the user."),
        optional("password", Str).about("basic and sasl: the password."),
        optional("key", Str).about("apikey: name of the header or query parameter."),
        optional("value", Str).about("apikey: what it holds."),
        optional("in", Str)
            .about("apikey: header, or query for HTTP. Default: header.")
            .values(&["header", "query"]),
        optional("mechanism", Str)
            .about("sasl: plain, scram-sha-256 or scram-sha-512. Default: plain.")
            .values(&["plain", "scram-sha-256", "scram-sha-512"]),
    ]
);

static SCALAR: Schema = Union(&[Str, Num, Bool, Null]);

static COLLECTION_VARIABLE: Schema = Object(&[
    field("key", Str).about("Name, used as {{name}}."),
    optional("value", Unknown).about("Its value. A map or list is kept as JSON text."),
    optional("enabled", Bool).about("false: the variable is left out."),
    optional("disabled", Bool).about("true: the variable is left out."),
]);

pub static GROUP_DEFINITION: Schema = Object(&[
    optional("$kind", Str)
        .about("collection or folder. Kept, not read: its place on disk decides.")
        .values(&["collection", "folder"])
        .unread(),
    optional("name", Str).about("Shown name. Default: the folder's name on disk."),
    optional("description", Str).about(NOTES).unread(),
    optional("order", Num)
        .about("Place among its siblings, low first. Without one it comes last, by name."),
    optional("scripts", Array(&GROUP_SCRIPT))
        .about("Run around every request below, the collection's first."),
    optional("auth", Object(GROUP_AUTH))
        .about("Login of every request below that has none of its own."),
    optional("variables", Array(&COLLECTION_VARIABLE))
        .about("Variables of a collection. A folder's are not read."),
]);

/// A row of `keyValueSourceSchema`, with the sentences of the file that holds it.
macro_rules! key_value_rows {
    ($key:expr, $value:expr, $disabled:expr) => {
        Object(&[
            field("key", Str).about($key),
            optional("value", Union(&[Str, Num, Bool, Null])).about($value),
            optional("disabled", Bool).about($disabled),
        ])
    };
}

static KEY_VALUE_ROW: Schema = key_value_rows!(
    "Name.",
    "Value. Empty when left out. {{variables}} allowed.",
    "true: not sent."
);
static HEADER_ROW: Schema = key_value_rows!(
    "Name.",
    "Value. {{variables}} allowed. A header whose value is empty is not sent.",
    "true: not sent."
);
/// Postman's `websocket-request` takes a query parameter without a key.
static WEBSOCKET_PARAM_ROW: Schema = Object(&[
    optional("key", Union(&[Str, Null])).about("Name. A row without one is not sent."),
    optional("value", Union(&[Str, Num, Bool, Null]))
        .about("Value. Empty when left out. {{variables}} allowed."),
    optional("disabled", Bool).about("true: not sent."),
]);
static EXAMPLE_ROW: Schema = key_value_rows!(
    "Name.",
    "Value. Empty when left out.",
    "true: as if it were not there."
);

/// `keyValueSourceSchema`: a map, or rows. Written where a field holds it: a schema tree is built of
/// `static` borrows, so a shared node cannot be returned by value.
macro_rules! key_value_source {
    ($row:ident) => {
        Union(&[Record(&SCALAR), Array(&$row)])
    };
}

pub static GRPC_REQUEST: Schema = Object(&[
    field("$kind", Literal("grpc-request")).about(FILE_KIND),
    field("name", Str).about(REQUEST_NAME),
    default("url", Str, DefaultStr("")).about(
        "host:port. {{variables}} allowed. Empty: localhost and grpc.port of config/application-local.yml, else 9090.",
    ),
    field("methodPath", Str).about("The method, as package.Service/Method. {{variables}} allowed."),
    optional("methodDescriptor", Str).about(
        "The method's schema in base64, as Postman saves it. Used when the .proto is missing or does not load.",
    ),
    optional(
        "message",
        Object(&[optional("content", Str).about(
            "The message as JSON, or a list of them when the method takes a stream. {{variables}} allowed; comments are taken out.",
        )]),
    )
    .about("What is sent."),
    optional("metadata", key_value_source!(KEY_VALUE_ROW)).about("Metadata to send."),
    optional("auth", Object(AUTH_FIELDS)).about(REQUEST_AUTH),
    optional("settings", Record(&Unknown))
        .about("Kept for Postman. No run reads it.")
        .unread(),
    optional(
        "schema",
        Object(&[
            optional("source", Str)
                .about("reflection: ask the server. Anything else, such as file, is not read.")
                .values(&["reflection", "file", "api"]),
            optional("location", Str).about("The .proto file, by path from the request's folder."),
        ]),
    )
    .about("Where the method's schema comes from."),
    optional("scripts", Array(&GRPC_SCRIPT)).about(REQUEST_SCRIPTS),
    optional("order", Num).about(REQUEST_ORDER),
]);

static FORM_DATA_ENTRY: Schema = Object(&[
    field("key", Str).about("Name of the part."),
    default("type", Enum(&["text", "file"]), DefaultStr("text")).about("What the part holds."),
    optional("value", Union(&[Str, Num, Bool, Null]))
        .about("text: what it holds. {{variables}} allowed."),
    optional("src", Str).about("file: the file to send, by path from the workspace root."),
    optional("contentType", Str)
        .about("file: its Content-Type. Default: from the file's extension."),
    optional("disabled", Bool).about("true: not sent."),
]);

/// A `body.content` row is a urlencoded field or a formdata part (record 103). Unlike
/// `FORM_DATA_ENTRY` it gives `type` no default, so a urlencoded field never gains one, and a
/// file part's `src` may name several files.
static BODY_CONTENT_ROW: Schema = Object(&[
    field("key", Str).about("Name of the field or part."),
    optional("type", Str)
        .about("formdata: text or file. Default: text.")
        .values(&["text", "file"]),
    optional("value", Union(&[Str, Num, Bool, Null]))
        .about("What it holds. {{variables}} allowed."),
    optional("src", Union(&[Str, Array(&Str)]))
        .about("type file: the file to send, or several, by path from the workspace root."),
    optional("contentType", Str)
        .about("type file: its Content-Type. Default: from the file's extension."),
    optional("disabled", Bool).about("true: not sent."),
]);

/// The body types a run sends (`preman_http`'s own list; a test holds them equal).
static BODY_TYPES: [&str; 10] = [
    "json",
    "text",
    "xml",
    "html",
    "javascript",
    "graphql",
    "urlencoded",
    "formdata",
    "file",
    "raw",
];

pub static HTTP_REQUEST: Schema = Object(&[
    field("$kind", Literal("http-request")).about(FILE_KIND),
    optional("name", Str).about("Shown name. Default: the file's name."),
    optional("description", Str).about(NOTES).unread(),
    field("url", Str).about("Address. {{variables}} allowed."),
    default("method", Str, DefaultStr("GET"))
        .about("GET, POST, PUT, PATCH, DELETE, HEAD or OPTIONS. Another method is an error.")
        .values(&["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]),
    optional("headers", key_value_source!(HEADER_ROW))
        .about("Headers to send, without the empty ones. auth wins over a header of the same name."),
    optional("queryParams", key_value_source!(KEY_VALUE_ROW))
        .about("Added to the url. One the url already has is not added."),
    optional(
        "body",
        Object(&[
            optional("type", Str)
                .about("Which body this is. It also gives the Content-Type: file by the file's extension, raw none.")
                .values(&BODY_TYPES),
            optional(
                "content",
                Union(&[Str, Record(&SCALAR), Array(&BODY_CONTENT_ROW)]),
            )
            .about(
                "The text to send, {{variables}} filled and comments kept; fields for urlencoded, a list of parts for formdata.",
            ),
            optional("formdata", Array(&FORM_DATA_ENTRY))
                .about("Older form of content for type formdata. It wins over content."),
            optional("urlencoded", key_value_source!(KEY_VALUE_ROW))
                .about("Older form of content for type urlencoded. It wins over content."),
            optional(
                "file",
                Object(&[field("src", Str)
                    .about("The file, by path from the workspace root. {{variables}} allowed.")]),
            )
            .about("type file: the file that is the body."),
            optional(
                "graphql",
                Object(&[
                    field("query", Str).about("The query. {{variables}} allowed."),
                    optional("variables", Str).about(
                        "Its variables as JSON text. {{variables}} allowed; comments are taken out.",
                    ),
                ]),
            )
            .about("type graphql: what is asked."),
        ]),
    )
    .about("What is sent."),
    optional("auth", Object(AUTH_FIELDS)).about(REQUEST_AUTH),
    optional("settings", Record(&Unknown))
        .about("Kept for Postman. No run reads it.")
        .unread(),
    optional("scripts", Array(&SCRIPT)).about(REQUEST_SCRIPTS),
    optional("order", Num).about(REQUEST_ORDER),
    optional("pathVariables", Unknown).about(
        "Kept for Postman: no run puts them in the url. A flow offers the {{variables}} in them.",
    ),
]);

/// A `kafka-message` key or value, as Postman writes it.
static KAFKA_CONTENT: &[Field] = &[
    optional("contentType", Enum(&["text", "json", "hex", "base64"]))
        .about("How content is written. text and json are sent as that text, hex and base64 as its bytes. Default: text."),
    field("content", Str).about("What is sent. {{variables}} allowed."),
];

/// preman's own encoding for a key or value Postman cannot express (record 124): a protobuf
/// message type from a `.proto`, or Avro through the request's schema registry.
static PREMAN_CODEC: &[Field] = &[
    field("format", Enum(&["protobuf", "avro"]))
        .about("How the JSON in content is encoded. It wins over contentType."),
    optional("proto", Str).about("protobuf: the .proto file, by path from the request's folder."),
    optional("message", Str).about("protobuf: the full message name, such as shop.v1.Order."),
    optional("subject", Str)
        .about("avro: the registry subject. Default: the topic, then -key or -value."),
    optional("schemaId", Num).about("avro: the registry's id of the schema. It wins over subject."),
];

static KAFKA_MESSAGE: Schema = Object(&[
    optional("$kind", Literal("kafka-message"))
        .about("What the entry is. Kept, not read.")
        .unread(),
    optional("id", Str).about(POSTMAN_ID).unread(),
    optional("name", Str)
        .about("Shown name. No run reads it.")
        .unread(),
    field("topic", Str).about("Topic to write to. {{variables}} allowed."),
    optional("key", Object(KAFKA_CONTENT)).about("The message's key. Left out: no key."),
    optional("value", Object(KAFKA_CONTENT)).about("The message's value. Left out: no value."),
    optional("headers", Array(&KEY_VALUE_ROW)).about("Headers of the message."),
    optional("partition", Num)
        .about("Partition to write to. Default: chosen from the key, or 0 without one."),
    optional("timestamp", Num).about("Milliseconds since 1970. Default: now."),
    optional("schema", Record(&Unknown))
        .about("Kept for Postman, not read. preman encodes by preman.key and preman.value.")
        .unread(),
    // preman's only addition to Postman's kafka-message; Postman rejects a file that has it.
    optional(
        "preman",
        Object(&[
            optional("key", Object(PREMAN_CODEC)).about("How the key is encoded."),
            optional("value", Object(PREMAN_CODEC)).about("How the value is encoded."),
        ]),
    )
    .about("preman's own: protobuf and Avro. Postman refuses a file that has it."),
]);

/// How a consumer reads a key or value back when the bytes alone do not say (record 124).
static PREMAN_READ_CODEC: &[Field] = &[
    field(
        "format",
        Enum(&["text", "json", "hex", "base64", "protobuf", "avro"]),
    )
    .about("How the bytes are read. avro needs schema.url or a connection with a registry."),
    optional("proto", Str).about("protobuf: the .proto file, by path from the request's folder."),
    optional("message", Str).about("protobuf: the full message name, such as shop.v1.Order."),
];

static KAFKA_TOPIC: Schema = Object(&[
    field("name", Str).about("Its name. {{variables}} allowed; a pattern, ^name, is an error."),
    optional("disabled", Bool).about("true: not read."),
    optional("description", Str).about(NOTES).unread(),
    optional("schema", Record(&Unknown))
        .about("Kept for Postman, not read. preman decodes by preman.key and preman.value.")
        .unread(),
    optional("partitions", Array(&Num)).about("Partitions to read. Default: all."),
    optional("startOffset", Str)
        .about("First offset to read, as text. It wins over startPosition. {{variables}} allowed."),
    optional("endOffset", Str).about("Last offset to read, as text. {{variables}} allowed."),
]);

/// Postman 12's `kafka-request`, field for field (record 124).
pub static KAFKA_REQUEST: Schema = Object(&[
    field("$kind", Literal("kafka-request")).about(FILE_KIND),
    optional("id", Str).about(POSTMAN_ID).unread(),
    field("name", Str).about(REQUEST_NAME),
    optional("description", Str).about(NOTES).unread(),
    optional("url", Array(&Str)).about(
        "Brokers, host:port each. {{variables}} allowed. Not together with preman.connection.",
    ),
    field("mode", Enum(&["producer", "consumer"])).about("Write messages, or read them."),
    optional("acknowledgements", Enum(&["none", "leader", "all"]))
        .about("producer: always sent as all; another value gives a warning."),
    optional("auth", Object(KAFKA_AUTH)).about(
        "Login. Default: the nearest folder's. Not together with preman.connection.",
    ),
    optional(
        "settings",
        Object(&[
            optional("secureConnection", Bool).about(
                "true: TLS. Default: false. Not together with preman.connection.",
            ),
            optional("strictSSL", Bool).about(
                "false: the certificate is not checked. Default: true. Not together with preman.connection.",
            ),
            optional(
                "compression",
                Enum(&["none", "gzip", "snappy", "lz4", "zstd"]),
            )
            .about("producer: how messages are packed. Default: none."),
        ]),
    )
    .about("How preman connects and writes."),
    optional(
        "schema",
        Object(&[
            optional("source", Str)
                .about("url: use the registry at url. With anything else it is not used.")
                .values(&["url"]),
            optional("url", Str).about(
                "The registry's address. {{variables}} allowed. Not together with preman.connection.",
            ),
        ]),
    )
    .about("The schema registry, for Avro."),
    optional("messages", Array(&KAFKA_MESSAGE))
        .about("producer: what to write, in order. At least one."),
    optional("topics", Array(&KAFKA_TOPIC)).about("consumer: what to read. At least one."),
    optional(
        "startPosition",
        Object(&[
            field("type", Enum(&["beginning", "end", "timestamp"]))
                .about("beginning: the oldest record. end: only new ones. timestamp: the first written at that time or later."),
            optional("timestamp", Num).about("type timestamp: milliseconds since 1970."),
        ]),
    )
    .about("consumer: where to start. Default: end."),
    optional(
        "stopAfter",
        Object(&[
            optional("maxRecords", Num).about("Stop after this many records. Default: 1000."),
            optional("maxDurationMs", Num).about(
                "Stop after this long, at most the request timeout. Default, also for 0: 30000, or that timeout with preman.stopAfter never.",
            ),
            optional("idleMs", Num)
                .about("Stop when no record came for this long. Default: never; 0 means the same."),
            optional(
                "endPosition",
                Object(&[
                    field("type", Str).about("Kept for Postman, not read.").unread(),
                    optional("timestamp", Num).about(
                        "Stop at the first record of this time or later. Milliseconds since 1970.",
                    ),
                ]),
            )
            .about("Where to stop."),
        ]),
    )
    .about("consumer: the first of these reached ends the read."),
    optional("scripts", Array(&KAFKA_SCRIPT)).about(REQUEST_SCRIPTS),
    optional("order", Num).about(REQUEST_ORDER),
    // preman's additions, where Postman has no field: the saved connection the request reaches
    // its cluster through (record 137), and for a consumer the start at the run's start, a
    // filter, read until the time is up, and how a key or value reads back. Postman rejects a
    // file that has it.
    optional(
        "preman",
        Object(&[
            optional("connection", Str).about(
                "Saved connection to use, by its name in .postman/connections.yaml. {{variables}} allowed.",
            ),
            optional("startPosition", Enum(&["run-start"]))
                .about("consumer: start at records written since the run began. It wins over startPosition."),
            optional(
                "filter",
                Object(&[
                    optional("key", Str).about("Keep records whose key is exactly this. {{variables}} allowed."),
                    optional("valueContains", Str)
                        .about("Keep records whose value has this text. {{variables}} allowed."),
                ]),
            )
            .about("consumer: which records to keep. Both must hold."),
            optional("stopAfter", Enum(&["never"]))
                .about("consumer: read until the time is up. stopAfter.maxRecords is then ignored."),
            optional("key", Object(PREMAN_READ_CODEC))
                .about("consumer: how keys are read. Default: guessed from the bytes."),
            optional("value", Object(PREMAN_READ_CODEC))
                .about("consumer: how values are read. Default: guessed from the bytes."),
        ]),
    )
    .about("preman's own. Postman refuses a file that has it."),
]);

/// preman's own `sql-request` (record 131). Postman 12 has a `data-request`, but its strict
/// schema has no scripts and pastes `{{vars}}` into the SQL as text, so preman keeps its own kind
/// and uses Postman's setting names where they mean the same.
pub static SQL_REQUEST: Schema = Object(&[
    field("$kind", Literal("sql-request")).about(FILE_KIND),
    optional("id", Str).about("Kept, not read.").unread(),
    field("name", Str).about(REQUEST_NAME),
    optional("description", Str).about(NOTES).unread(),
    field("connection", Str).about(SAVED_CONNECTION),
    default("query", Str, DefaultStr(""))
        .about("One statement. A {{variable}} becomes a parameter, or a quoted name after FROM and the like. Comments keep it as typed."),
    optional(
        "settings",
        Object(&[
            optional("rowLimit", Num).about("Rows to read at most. Default: 1000; 0 means no limit."),
            optional("queryTimeoutMs", Num)
                .about("How long the statement may take, in milliseconds. Default: 30000; 0 means no limit."),
            optional("mutationsEnabled", Bool).about(
                "true: writes may run, undone or refused without --commit in the CLI; the app asks. Default: false, read-only.",
            ),
            optional("schema", Str)
                .about("Postgres: the schema of names without one. It wins over the connection's."),
        ]),
    )
    .about("How the statement runs."),
    optional("scripts", Array(&SCRIPT)).about(REQUEST_SCRIPTS),
    optional("order", Num).about(REQUEST_ORDER),
]);

/// `.postman/connections.yaml` one level deep. Each entry has the shape of its own kind, one of
/// the schemas below (record 137).
pub static CONNECTIONS_FILE: Schema = Record(&Unknown);

const CONNECTION_KIND: &str = "What it reaches: sql, kafka or redis. Left out: sql.";
const CONNECTION_LABEL: &str = "Short text shown beside its name, such as prod.";
static CONNECTION_KINDS: [&str; 3] = ["sql", "kafka", "redis"];

/// A database, the entry of a file older than `kind` (record 131).
pub static SQL_CONNECTION: Schema = Object(&[
    optional("kind", Str)
        .about(CONNECTION_KIND)
        .values(&CONNECTION_KINDS),
    field("url", Str)
        .about("Address with its login: mysql://, mariadb://, tidb://, postgres://, postgresql:// or sqlite:. {{variables}} allowed."),
    optional("label", Str).about(CONNECTION_LABEL),
]);

/// A Kafka cluster (record 137), its switches under the names a `kafka-request` gives them.
pub static KAFKA_CONNECTION: Schema = Object(&[
    field("kind", Str)
        .about("kafka, for a Kafka cluster.")
        .values(&["kafka"]),
    field("brokers", Array(&Str))
        .about("host:port each. A {{variable}} may hold several, with commas between."),
    optional("secureConnection", Bool).about("true: TLS. Default: false."),
    optional("strictSSL", Bool)
        .about("false: the certificates of brokers and registry are not checked. Default: true."),
    optional(
        "sasl",
        Object(&[
            field("mechanism", Str)
                .about("plain, scram-sha-256 or scram-sha-512.")
                .values(&["plain", "scram-sha-256", "scram-sha-512"]),
            field("username", Str).about("The user. {{variables}} allowed."),
            field("password", Str).about("The password. {{variables}} allowed."),
        ]),
    )
    .about("Login. Left out: none."),
    optional(
        "schemaRegistry",
        Object(&[field("url", Str)
            .about("Its address, with a login when it needs one. {{variables}} allowed.")]),
    )
    .about("The schema registry, for Avro."),
    optional("label", Str).about(CONNECTION_LABEL),
]);

/// A Redis server's entry (record 138).
pub static REDIS_CONNECTION: Schema = Object(&[
    field("kind", Str)
        .about("redis, for a Redis server.")
        .values(&["redis"]),
    field("url", Str).about(
        "redis:// or rediss:// address: user:password@host:port/database. {{variables}} allowed.",
    ),
    optional("label", Str).about(CONNECTION_LABEL),
]);

/// What can be read of an entry whose `kind` this preman does not know. Its label may be
/// anything, so an entry of a later preman still loads.
pub static UNKNOWN_CONNECTION: Schema = Object(&[
    field("kind", Str).about("A kind this preman does not know. The connection is only listed."),
    optional("label", Unknown).about(CONNECTION_LABEL),
]);

/// preman's own `redis-request` (record 138): the one command a run sends, as redis-cli reads it, and
/// the connection it goes to. Postman has no Redis kind.
pub static REDIS_REQUEST: Schema = Object(&[
    field("$kind", Literal("redis-request")).about(FILE_KIND),
    optional("id", Str).about("Kept, not read.").unread(),
    field("name", Str).about(REQUEST_NAME),
    optional("description", Str).about(NOTES).unread(),
    field("connection", Str).about(SAVED_CONNECTION),
    default("command", Str, DefaultStr(""))
        .about("One command, written as for redis-cli. A {{variable}} is always one argument."),
    optional(
        "settings",
        Object(&[
            optional("timeoutMs", Num).about(
                "How long the command may take, in milliseconds. Default: 30000; 0 means no limit.",
            ),
            optional("mutationsEnabled", Bool)
                .about("true: commands that write may run. Default: false, read-only."),
        ]),
    )
    .about("How the command runs."),
    optional("scripts", Array(&SCRIPT)).about(REQUEST_SCRIPTS),
    optional("order", Num).about(REQUEST_ORDER),
]);

/// Postman 12's `websocket-request`: the handshake, and the folder its saved messages are in. Postman
/// has no `auth`, `scripts` or `preman` here, and may drop them when it saves the file.
pub static WEBSOCKET_REQUEST: Schema = Object(&[
    field("$kind", Literal("websocket-request")).about(FILE_KIND),
    optional("id", Str).about(POSTMAN_ID).unread(),
    optional("name", Str).about("Shown name. Default: the file's name."),
    optional("description", Str).about(NOTES).unread(),
    default("url", Str, DefaultStr(""))
        .about("ws:// or wss:// address. {{variables}} allowed. Without a scheme it is ws://."),
    optional("headers", key_value_source!(HEADER_ROW)).about(
        "Headers of the handshake. Sec-WebSocket-Protocol offers subprotocols, with commas between.",
    ),
    optional("queryParams", key_value_source!(WEBSOCKET_PARAM_ROW))
        .about("Added to the url. One the url already has is not added."),
    optional(
        "settings",
        Object(&[
            optional("handshakeTimeout", Num).about(
                "How long the handshake may take, in milliseconds. Default: 0, the request timeout.",
            ),
            optional("maxPayload", Num)
                .about("Largest message to receive, in MB. Default: 10; 0 means 256."),
            optional("strictSSL", Bool)
                .about("false: the server's certificate is not checked. Default: true."),
            optional("retryCount", Num)
                .about("Kept for Postman. preman does not connect again; lint warns above 0."),
            optional("retryDelay", Num)
                .about("Kept for Postman, not read.")
                .unread(),
        ]),
    )
    .about("How preman connects."),
    optional("messages", Str).about(
        "Folder of the saved messages, by path from the request's folder. Without it there are none.",
    ),
    optional("examples", Str)
        .about("Folder of Postman's saved conversations. Kept, not read.")
        .unread(),
    optional("auth", Object(AUTH_FIELDS)).about(REQUEST_AUTH),
    optional("scripts", Array(&WEBSOCKET_SCRIPT)).about(REQUEST_SCRIPTS),
    optional("order", Num).about(REQUEST_ORDER),
    optional(
        "preman",
        Object(&[
            optional("send", Array(&Str)).about(
                "Names of the saved messages a run sends, in this order. Left out: it only listens.",
            ),
            optional(
                "stopAfter",
                Object(&[
                    optional("maxMessages", Num)
                        .about("Stop after receiving this many messages. Default: no limit."),
                    optional("idleMs", Num).about(
                        "Stop when no message was sent or received for this long. 0 or left out: 2000.",
                    ),
                    optional("maxDurationMs", Num).about(
                        "Stop when the connection was open this long. 0 or left out: 30000; at most 30 minutes.",
                    ),
                ]),
            )
            .about("The first of these reached ends the run."),
        ]),
    )
    .about("preman's own: what a run does. Postman may drop it when it saves the file."),
]);

/// Postman 12's `websocket-message`: one saved message, in the folder its request names.
pub static WEBSOCKET_MESSAGE: Schema = Object(&[
    field("$kind", Literal("websocket-message")).about(FILE_KIND),
    optional("id", Str).about(POSTMAN_ID).unread(),
    optional("name", Str).about("Name preman.send picks it by. Default: the file's name."),
    field(
        "contentType",
        Enum(&["text", "json", "xml", "html", "hex", "base64"]),
    )
    .about("How content is written. hex and base64 are sent as binary, the others as text."),
    field("content", Str)
        .about("What is sent. {{variables}} allowed; comments are taken out of json."),
    optional("order", Num).about("Place among the messages, low first. Without one it is 0."),
]);

/// Postman's v3 `http-example` file (plan mock-server, decision 2). `request` is what the
/// example was saved from; `response` is what a mock answers. `statusCode` is the one field a
/// mock cannot do without.
pub static HTTP_EXAMPLE: Schema = Object(&[
    field("$kind", Literal("http-example")).about(FILE_KIND),
    optional("name", Str).about("Shown name. Default: the file's name."),
    optional("description", Str).about("Notes for people. The mock does not read it.").unread(),
    optional(
        "request",
        Object(&[
            optional("method", Str).about("Method a call must have. Default: the request's own."),
            optional("url", Str).about(
                "Its path and query are matched. :id, or a {{variable}} without a value, matches one path segment. A mock needs a url.",
            ),
            optional("headers", key_value_source!(EXAMPLE_ROW))
                .about("Compared for the names a call lists in x-mock-match-request-headers."),
            optional("queryParams", key_value_source!(EXAMPLE_ROW))
                .about("Query parameters a call must have. A {{variable}} without a value matches any value."),
            optional("body", Record(&Unknown))
                .about("Compared when a call sends x-mock-match-request-body: true.")
                .known(&[
                    optional("type", Str)
                        .about("Gives the Content-Type to compare when headers have none.")
                        .values(&["json", "text", "xml", "html", "javascript", "graphql", "urlencoded"]),
                    optional("content", Unknown)
                        .about("The body to compare: as JSON when both are JSON, else as text."),
                ]),
        ]),
    )
    .about("The call this answers."),
    field(
        "response",
        Object(&[
            field("statusCode", Num).about("Status to answer. The mock serves whole numbers from 100 to 999."),
            optional("statusText", Str)
                .about("The status in words. Kept, the mock does not send it.")
                .unread(),
            optional("headers", key_value_source!(EXAMPLE_ROW)).about(
                "Headers to answer. Lengths, encodings and connection are the mock's own.",
            ),
            optional(
                "body",
                Object(&[
                    optional("type", Str)
                        .about("Gives the Content-Type when headers have none.")
                        .values(&["json", "text", "xml", "html"]),
                    optional("content", Unknown)
                        .about("The body: text, or a value sent as JSON. Templates such as {{$guid}} are filled."),
                ]),
            )
            .about("The body to answer."),
        ]),
    )
    .about("What the mock answers."),
    optional("order", Num).about("Place among the request's examples, low first."),
]);

pub static OTHER_REQUEST: Schema = Object(&[
    field("$kind", Str)
        .about("What the file is. preman lists a kind it does not know and cannot run it."),
    optional("name", Str).about("Shown name. Default: the file's name."),
    optional("order", Num).about(REQUEST_ORDER),
]);

static ENVIRONMENT_VALUE: Schema = Object(&[
    field("key", Str).about("Name, used as {{name}}."),
    optional("value", Union(&[Str, Num, Bool, Null])).about("Its value. Empty when left out."),
    optional("enabled", Bool).about("false: the variable is left out."),
    optional("type", Str)
        .about("Postman's default or secret. Kept, not read.")
        .values(&["default", "secret"])
        .unread(),
]);

pub static ENVIRONMENT: Schema = Object(&[
    optional("name", Str).about("Name to pick it by. Default: the file's name."),
    default("values", Array(&ENVIRONMENT_VALUE), EmptyArray).about("Its variables."),
]);

/// A code mock's `config.yaml`. It only describes the file: `mocks::read_mock` reads it by itself,
/// so that a mock with a wrong value is still listed. Most wrong values are ignored without a word.
pub static MOCK_MANIFEST: Schema = Object(&[
    field("name", Str).about("Shown name. A mock without one is not listed."),
    optional("slug", Str).about("Name to start it by. Default: the folder's name."),
    optional("id", Str).about("Postman's id. preman keeps the mock's own settings under it."),
    optional("version", Num)
        .about("Kept for Postman, not read.")
        .unread(),
    optional("port", Num).about("Port to listen on, 1 to 65535. Default: a free one from 4500."),
    optional("enableSession", Bool).about(
        "true: pm.state is kept apart for each x-mock-session a call names. Default: false, one for all.",
    ),
    optional("scenarios", Array(&MOCK_SCENARIO))
        .about("The scripts it can answer with. Default: one, default.js."),
    optional("handlerSrc", Str)
        .about("Older form of scenarios: the only script. Read when there are no scenarios."),
    optional("origin", Unknown).about("Where unmatched calls go in Postman. Ignored, with a note."),
    optional(
        "overrides",
        Object(&[optional("bypass", Unknown).about("Ignored, with a note.")]),
    )
    .about("Postman's own settings. preman uses none of them."),
]);

static MOCK_SCENARIO: Schema = Object(&[
    field("name", Str).about("Name a call asks for in x-mock-scenario. One without a name, or a repeated one, is dropped."),
    optional("path", Str).about(
        "The script, by path from the mock's folder. Default: ./<name>.js, or ./default.js for the default one.",
    ),
    optional("handler", Str).about("Older name of path, which wins over it."),
    optional("default", Bool)
        .about("true: answers calls that name no scenario. Default: the first one."),
    optional(
        "conditions",
        Object(&[
            optional(
                "latency",
                Object(&[optional("delay_ms", Num).about("How long to wait, in whole milliseconds.")]),
            )
            .about("Answers late."),
            optional(
                "rate_limit",
                Object(&[optional("requests_per_minute", Num)
                    .about("Calls let through in a minute. The rest get 429.")]),
            )
            .about("Limits calls."),
            optional(
                "chaos",
                Object(&[
                    optional("failure_rate", Num).about("Calls that fail, in percent, 0 to 100."),
                    optional("status_code", Num).about("Their status, 100 to 999. Default: 500."),
                ]),
            )
            .about("Fails some calls."),
            optional(
                "error",
                Object(&[optional("status_code", Num)
                    .about("The status, 100 to 999. Default: 500.")]),
            )
            .about("Fails every call, also when it is empty."),
        ]),
    )
    .about("Trouble to act out before the script runs."),
]);
