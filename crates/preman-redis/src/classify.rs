//! What a command may do, read from its words alone, so a request is judged before anything is sent
//! and lint judges it without a server (record 138).
//!
//! The lists say what is known to be safe: a command on none of them is [`Access::Unknown`], and a
//! read-only request refuses it.

use preman_errors::{Exit, PremanError};

use crate::command::{Command, CommandText};

/// What sending a command may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Changes no data and no server state another client sees.
    Read,
    /// Changes keys, or reaches other clients as `PUBLISH` does.
    Write,
    /// Runs or stores a script or function, which can do anything.
    Script,
    /// Changes the server, or reads its secrets as `CONFIG GET requirepass` does.
    Admin,
    /// A command preman does not know: a module's, or a newer server's.
    Unknown,
    /// Turns the connection into a stream of messages, which a request cannot hold.
    Stream,
}

/// Commands that read, whatever their arguments.
const READS: &[&str] = &[
    // Connection and transactions: what they change ends with the connection.
    "ASKING",
    "AUTH",
    "DISCARD",
    "ECHO",
    "EXEC",
    "HELLO",
    "MULTI",
    "PING",
    "QUIT",
    "READONLY",
    "READWRITE",
    "RESET",
    "SELECT",
    "UNWATCH",
    "WAIT",
    "WAITAOF",
    "WATCH",
    // Server
    "COMMAND",
    "DBSIZE",
    "INFO",
    "LASTSAVE",
    "LOLWUT",
    "PUBSUB",
    "ROLE",
    "TIME",
    // Keys
    "DUMP",
    "EXISTS",
    "EXPIRETIME",
    "KEYS",
    "OBJECT",
    "PEXPIRETIME",
    "PTTL",
    "RANDOMKEY",
    "SCAN",
    "SORT_RO",
    "TOUCH",
    "TTL",
    "TYPE",
    // Strings and bitmaps
    "BITCOUNT",
    "BITFIELD_RO",
    "BITPOS",
    "DIGEST",
    "GET",
    "GETBIT",
    "GETRANGE",
    "LCS",
    "MGET",
    "STRLEN",
    "SUBSTR",
    // Hashes
    "HEXISTS",
    "HEXPIRETIME",
    "HGET",
    "HGETALL",
    "HKEYS",
    "HLEN",
    "HMGET",
    "HPEXPIRETIME",
    "HPTTL",
    "HRANDFIELD",
    "HSCAN",
    "HSTRLEN",
    "HTTL",
    "HVALS",
    // Lists
    "LINDEX",
    "LLEN",
    "LPOS",
    "LRANGE",
    // Sets
    "SCARD",
    "SDIFF",
    "SINTER",
    "SINTERCARD",
    "SISMEMBER",
    "SMEMBERS",
    "SMISMEMBER",
    "SRANDMEMBER",
    "SSCAN",
    "SUNION",
    // Sorted sets, geo and HyperLogLog
    "GEODIST",
    "GEOHASH",
    "GEOPOS",
    "GEORADIUSBYMEMBER_RO",
    "GEORADIUS_RO",
    "GEOSEARCH",
    "PFCOUNT",
    "ZCARD",
    "ZCOUNT",
    "ZDIFF",
    "ZINTER",
    "ZINTERCARD",
    "ZLEXCOUNT",
    "ZMSCORE",
    "ZRANDMEMBER",
    "ZRANGE",
    "ZRANGEBYLEX",
    "ZRANGEBYSCORE",
    "ZRANK",
    "ZREVRANGE",
    "ZREVRANGEBYLEX",
    "ZREVRANGEBYSCORE",
    "ZREVRANK",
    "ZSCAN",
    "ZSCORE",
    "ZUNION",
    // Streams
    "XINFO",
    "XLEN",
    "XPENDING",
    "XRANGE",
    "XREAD",
    "XREVRANGE",
    // Vector sets
    "VCARD",
    "VDIM",
    "VEMB",
    "VGETATTR",
    "VINFO",
    "VISMEMBER",
    "VLINKS",
    "VRANDMEMBER",
    "VRANGE",
    "VSIM",
    // The modules Redis ships
    "BF.CARD",
    "BF.EXISTS",
    "BF.INFO",
    "BF.MEXISTS",
    "BF.SCANDUMP",
    "CF.COUNT",
    "CF.EXISTS",
    "CF.INFO",
    "CF.MEXISTS",
    "CF.SCANDUMP",
    "CMS.INFO",
    "CMS.QUERY",
    "FT.AGGREGATE",
    "FT.DICTDUMP",
    "FT.EXPLAIN",
    "FT.EXPLAINCLI",
    "FT.INFO",
    "FT.PROFILE",
    "FT.SEARCH",
    "FT.SPELLCHECK",
    "FT.SUGGET",
    "FT.SUGLEN",
    "FT.SYNDUMP",
    "FT.TAGVALS",
    "FT._LIST",
    "JSON.ARRINDEX",
    "JSON.ARRLEN",
    "JSON.GET",
    "JSON.MGET",
    "JSON.OBJKEYS",
    "JSON.OBJLEN",
    "JSON.RESP",
    "JSON.STRLEN",
    "JSON.TYPE",
    "TDIGEST.BYRANK",
    "TDIGEST.BYREVRANK",
    "TDIGEST.CDF",
    "TDIGEST.INFO",
    "TDIGEST.MAX",
    "TDIGEST.MIN",
    "TDIGEST.QUANTILE",
    "TDIGEST.RANK",
    "TDIGEST.REVRANK",
    "TDIGEST.TRIMMED_MEAN",
    "TOPK.COUNT",
    "TOPK.INFO",
    "TOPK.LIST",
    "TOPK.QUERY",
    "TS.GET",
    "TS.INFO",
    "TS.MGET",
    "TS.MRANGE",
    "TS.MREVRANGE",
    "TS.QUERYINDEX",
    "TS.RANGE",
    "TS.REVRANGE",
];

/// Commands whose first argument decides, with the ones that read. Any other is what the second
/// field says.
const CONTAINERS: &[(&str, Access, &[&str])] = &[
    (
        "ACL",
        Access::Admin,
        &["CAT", "DRYRUN", "GENPASS", "HELP", "WHOAMI"],
    ),
    (
        "CLIENT",
        Access::Admin,
        &[
            "GETNAME",
            "GETREDIR",
            "HELP",
            "ID",
            "INFO",
            "LIST",
            "SETINFO",
            "SETNAME",
            "TRACKINGINFO",
        ],
    ),
    (
        "CLUSTER",
        Access::Admin,
        &[
            "COUNT-FAILURE-REPORTS",
            "COUNTKEYSINSLOT",
            "GETKEYSINSLOT",
            "HELP",
            "INFO",
            "KEYSLOT",
            "LINKS",
            "MYID",
            "MYSHARDID",
            "NODES",
            "REPLICAS",
            "SHARDS",
            "SLAVES",
            "SLOT-STATS",
            "SLOTS",
        ],
    ),
    // No reads: `CONFIG GET` answers with `requirepass` and `masterauth`.
    ("CONFIG", Access::Admin, &[]),
    (
        "FUNCTION",
        Access::Script,
        &["DUMP", "HELP", "LIST", "STATS"],
    ),
    (
        "LATENCY",
        Access::Admin,
        &["DOCTOR", "GRAPH", "HELP", "HISTOGRAM", "HISTORY", "LATEST"],
    ),
    (
        "MEMORY",
        Access::Admin,
        &["DOCTOR", "HELP", "MALLOC-STATS", "STATS", "USAGE"],
    ),
    ("MODULE", Access::Admin, &["HELP", "LIST"]),
    ("SCRIPT", Access::Script, &["EXISTS", "HELP", "SHOW"]),
    (
        "SENTINEL",
        Access::Admin,
        &[
            "CKQUORUM",
            "GET-MASTER-ADDR-BY-NAME",
            "HELP",
            "MASTER",
            "MASTERS",
            "MYID",
            "REPLICAS",
            "SENTINELS",
            "SLAVES",
        ],
    ),
    ("SLOWLOG", Access::Admin, &["GET", "HELP", "LEN"]),
];

/// Commands that read unless one of these words follows their key.
const READS_UNLESS: &[(&str, &[&str])] = &[
    ("GEORADIUS", &["STORE", "STOREDIST"]),
    ("GEORADIUSBYMEMBER", &["STORE", "STOREDIST"]),
    ("SORT", &["STORE"]),
];
/// Where the arguments after the key start.
const AFTER_KEY: usize = 2;

const WRITES: &[&str] = &[
    "APPEND",
    "BITFIELD",
    "BITOP",
    "BLMOVE",
    "BLMPOP",
    "BLPOP",
    "BRPOP",
    "BRPOPLPUSH",
    "BZMPOP",
    "BZPOPMAX",
    "BZPOPMIN",
    "COPY",
    "DECR",
    "DECRBY",
    "DEL",
    "DELEX",
    "EXPIRE",
    "EXPIREAT",
    "FLUSHALL",
    "FLUSHDB",
    "GEOADD",
    "GEOSEARCHSTORE",
    "GETDEL",
    "GETEX",
    "GETSET",
    "HDEL",
    "HEXPIRE",
    "HEXPIREAT",
    "HGETDEL",
    "HGETEX",
    "HINCRBY",
    "HINCRBYFLOAT",
    "HMSET",
    "HPERSIST",
    "HPEXPIRE",
    "HPEXPIREAT",
    "HSET",
    "HSETEX",
    "HSETNX",
    "INCR",
    "INCRBY",
    "INCRBYFLOAT",
    "LINSERT",
    "LMOVE",
    "LMPOP",
    "LPOP",
    "LPUSH",
    "LPUSHX",
    "LREM",
    "LSET",
    "LTRIM",
    "MIGRATE",
    "MOVE",
    "MSET",
    "MSETEX",
    "MSETNX",
    "PERSIST",
    "PEXPIRE",
    "PEXPIREAT",
    "PFADD",
    "PFMERGE",
    "PSETEX",
    "PUBLISH",
    "RENAME",
    "RENAMENX",
    "RESTORE",
    "RESTORE-ASKING",
    "RPOP",
    "RPOPLPUSH",
    "RPUSH",
    "RPUSHX",
    "SADD",
    "SDIFFSTORE",
    "SET",
    "SETBIT",
    "SETEX",
    "SETNX",
    "SETRANGE",
    "SINTERSTORE",
    "SMOVE",
    "SPOP",
    "SPUBLISH",
    "SREM",
    "SUNIONSTORE",
    "SWAPDB",
    "UNLINK",
    "VADD",
    "VREM",
    "VSETATTR",
    "XACK",
    "XACKDEL",
    "XADD",
    "XAUTOCLAIM",
    "XCLAIM",
    "XDEL",
    "XDELEX",
    "XGROUP",
    "XREADGROUP",
    "XSETID",
    "XTRIM",
    "ZADD",
    "ZDIFFSTORE",
    "ZINCRBY",
    "ZINTERSTORE",
    "ZMPOP",
    "ZPOPMAX",
    "ZPOPMIN",
    "ZRANGESTORE",
    "ZREM",
    "ZREMRANGEBYLEX",
    "ZREMRANGEBYRANK",
    "ZREMRANGEBYSCORE",
    "ZUNIONSTORE",
];

/// The `_RO` forms are here too: the server keeps them from writing keys, but Redis 7.4 still runs
/// `SLOWLOG RESET` inside one, and an endless script blocks every client after preman timed out.
const SCRIPTS: &[&str] = &[
    "EVAL",
    "EVALSHA",
    "EVALSHA_RO",
    "EVAL_RO",
    "FCALL",
    "FCALL_RO",
];

const ADMINS: &[&str] = &[
    "BGREWRITEAOF",
    "BGSAVE",
    "DEBUG",
    "FAILOVER",
    "PFDEBUG",
    "PFSELFTEST",
    "REPLICAOF",
    "SAVE",
    "SHUTDOWN",
    "SLAVEOF",
];

const STREAMS: &[&str] = &[
    "MONITOR",
    "PSUBSCRIBE",
    "PSYNC",
    "PUNSUBSCRIBE",
    "REPLCONF",
    "SSUBSCRIBE",
    "SUBSCRIBE",
    "SUNSUBSCRIBE",
    "SYNC",
    "UNSUBSCRIBE",
];
/// `CLIENT REPLY OFF` stops the server answering, so no reply could be matched to its command.
const SILENCING: (&str, &str) = ("CLIENT", "REPLY");

/// The words that decide a container command's access: its name and its subcommand.
const DECIDING_WORDS: usize = 2;

/// What `command` may do.
pub fn classify(command: &Command) -> Access {
    let name = command.word(0);
    let name = name.as_str();
    let first = command.word(1);
    if STREAMS.contains(&name) || (name, first.as_str()) == SILENCING {
        return Access::Stream;
    }
    if READS.contains(&name) {
        return Access::Read;
    }
    if WRITES.contains(&name) {
        return Access::Write;
    }
    if SCRIPTS.contains(&name) {
        return Access::Script;
    }
    if ADMINS.contains(&name) {
        return Access::Admin;
    }
    if let Some((_, otherwise, reads)) = CONTAINERS.iter().find(|(word, ..)| *word == name) {
        return if reads.contains(&first.as_str()) {
            Access::Read
        } else {
            *otherwise
        };
    }
    if let Some((_, words)) = READS_UNLESS.iter().find(|(word, _)| *word == name) {
        let stores = (AFTER_KEY..command.arguments.len())
            .any(|index| words.contains(&command.word(index).as_str()));
        return if stores { Access::Write } else { Access::Read };
    }
    Access::Unknown
}

/// Whether `command` may be sent, judged before anything is.
pub fn permit(command: &Command, mutations_enabled: bool) -> Result<(), PremanError> {
    match refusal(command, mutations_enabled) {
        None => Ok(()),
        Some(refusal) => Err(PremanError::new(refusal.message)
            .with_exit_code(refusal.exit)
            .with_details([refusal.remedy])),
    }
}

/// Why a command may not be sent, for a run and for lint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub access: Access,
    pub message: String,
    pub remedy: String,
    exit: Exit,
}

/// Why `command` may not be sent, or `None` when it may.
pub fn refusal(command: &Command, mutations_enabled: bool) -> Option<Refusal> {
    let access = classify(command);
    let shown = named(command);
    let reason = match access {
        Access::Read => return None,
        Access::Stream => {
            return Some(Refusal {
                access,
                message: format!("{shown} is not supported in a Redis request"),
                remedy: "PUBLISH and every other command that answers once can run".to_owned(),
                exit: Exit::Cli,
            });
        }
        _ if mutations_enabled => return None,
        Access::Write => format!("{shown} changes data"),
        Access::Script => format!("{shown} runs or stores a script, which can change data"),
        Access::Admin => format!("{shown} administers the server"),
        Access::Unknown => format!("preman does not know whether {shown} changes data"),
    };
    Some(Refusal {
        access,
        message: format!("{reason}, and this request is read-only"),
        remedy: "set settings.mutationsEnabled to true to send it".to_owned(),
        exit: Exit::Business,
    })
}

/// Why the command in `text` will be refused whatever its tokens resolve to, for a reader that
/// resolves none. A command that a token names, or whose subcommand is one, is left to the run.
pub fn refusal_as_written(text: &CommandText, mutations_enabled: bool) -> Option<Refusal> {
    let command = text.as_written();
    let deciding = if is_container(&command.word(0)) {
        DECIDING_WORDS
    } else {
        1
    };
    text.is_literal(deciding)
        .then(|| refusal(&command, mutations_enabled))
        .flatten()
}

fn is_container(name: &str) -> bool {
    CONTAINERS.iter().any(|(word, ..)| *word == name)
}

/// The command as an error names it: `CONFIG SET`, `GET`.
fn named(command: &Command) -> String {
    let name = command.word(0);
    let first = command.word(1);
    let container = is_container(&name);
    if container && !first.is_empty() {
        format!("{name} {first}")
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(line: &str) -> Command {
        crate::command::parse(line).expect(line).as_written()
    }

    fn access(line: &str) -> Access {
        classify(&command(line))
    }

    #[test]
    fn given_commands_when_classified_then_each_kind_is_told() {
        for (expected, lines) in [
            (
                Access::Read,
                vec![
                    "get order:1",
                    "HGETALL h",
                    "SCAN 0",
                    "MULTI",
                    "EXEC",
                    "SELECT 2",
                    "SORT list BY weight_* LIMIT 0 5",
                    "SORT store",
                    "GEORADIUS g 0 0 10 km",
                    "ACL WHOAMI",
                    "client list",
                    "MEMORY USAGE k",
                    "CLUSTER SLOTS",
                    "SCRIPT EXISTS abc",
                    "FT.SEARCH idx *",
                    "PUBSUB CHANNELS",
                ],
            ),
            (
                Access::Write,
                vec![
                    "SET k v",
                    "del k",
                    "PUBLISH orders hi",
                    "FLUSHALL",
                    "FLUSHDB ASYNC",
                    "GETEX k",
                    "SORT list store copy",
                    "GEORADIUSBYMEMBER g m 1 km STOREDIST d",
                    "XREADGROUP GROUP g c STREAMS s >",
                ],
            ),
            (
                Access::Script,
                vec![
                    "EVAL \"return 1\" 0",
                    "EVALSHA abc 0",
                    "FCALL f 0",
                    "EVAL_RO \"return 1\" 0",
                    "evalsha_ro abc 0",
                    "FCALL_RO f 0",
                    "SCRIPT LOAD x",
                    "FUNCTION LOAD x",
                ],
            ),
            (
                Access::Admin,
                vec![
                    "CONFIG SET maxmemory 1",
                    "CONFIG GET requirepass",
                    "CONFIG",
                    "SHUTDOWN NOSAVE",
                    "DEBUG SLEEP 1",
                    "ACL SETUSER x",
                    "ACL LIST",
                    "CLIENT KILL ID 1",
                    "MODULE LOAD x",
                    "CLUSTER RESET",
                    "REPLICAOF NO ONE",
                    "SLOWLOG RESET",
                ],
            ),
            (
                Access::Unknown,
                vec!["NEWCMD k", "JSON.SET k $ 1", "\"GET \" k", "\"\""],
            ),
            (
                Access::Stream,
                vec![
                    "SUBSCRIBE a",
                    "psubscribe a*",
                    "SSUBSCRIBE a",
                    "MONITOR",
                    "PSYNC ? -1",
                    "CLIENT REPLY OFF",
                ],
            ),
        ] {
            for line in lines {
                assert_eq!(access(line), expected, "{line}");
            }
        }
    }

    #[test]
    fn given_the_lists_when_compared_then_no_command_is_on_two() {
        let mut names = [READS, WRITES, SCRIPTS, ADMINS, STREAMS]
            .concat()
            .into_iter()
            .chain(CONTAINERS.iter().map(|(name, ..)| *name))
            .chain(READS_UNLESS.iter().map(|(name, _)| *name))
            .collect::<Vec<_>>();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    #[test]
    fn given_a_read_only_request_when_a_command_may_write_then_the_error_says_which_and_why() {
        for (line, message) in [
            ("SET k v", "SET changes data, and this request is read-only"),
            (
                "EVAL x 0",
                "EVAL runs or stores a script, which can change data, and this request is read-only",
            ),
            (
                "config set maxmemory 1",
                "CONFIG SET administers the server, and this request is read-only",
            ),
            (
                "NEWCMD k",
                "preman does not know whether NEWCMD changes data, and this request is read-only",
            ),
        ] {
            let error = permit(&command(line), false).unwrap_err();
            assert_eq!(error.message, message);
            assert_eq!(error.exit_code, Exit::Business);
            assert!(error.details[0].contains("mutationsEnabled"));
            assert!(permit(&command(line), true).is_ok(), "{line}");
        }
        assert!(permit(&command("GET k"), false).is_ok());
    }

    #[test]
    fn given_a_streaming_command_when_writes_are_on_then_it_is_refused_all_the_same() {
        for mutations_enabled in [false, true] {
            let error = permit(&command("SUBSCRIBE orders"), mutations_enabled).unwrap_err();
            assert_eq!(error.exit_code, Exit::Cli);
            assert_eq!(
                error.message,
                "SUBSCRIBE is not supported in a Redis request"
            );
        }
    }

    /// Runs without a server, where the live test only compares flags.
    #[test]
    fn given_scripts_and_server_state_commands_when_writes_are_off_then_each_is_refused() {
        for text in [
            "EVAL x 0",
            "EVALSHA x 0",
            "FCALL x 0",
            "EVAL_RO x 0",
            "EVALSHA_RO x 0",
            "FCALL_RO x 0",
            "SCRIPT LOAD x",
            "SCRIPT FLUSH",
            "SCRIPT KILL",
            "FUNCTION LOAD x",
            "FUNCTION DELETE x",
            "FUNCTION FLUSH",
            "FUNCTION RESTORE x",
            "FUNCTION KILL",
            "CONFIG GET requirepass",
            "CONFIG SET maxmemory 1",
            "CONFIG RESETSTAT",
            "CONFIG REWRITE",
            "SHUTDOWN",
            "DEBUG SLEEP 1",
            "SAVE",
            "BGSAVE",
            "BGREWRITEAOF",
            "FAILOVER",
            "REPLICAOF NO ONE",
            "SLAVEOF NO ONE",
            "ACL SETUSER app",
            "ACL DELUSER app",
            "ACL LOAD",
            "ACL SAVE",
            "ACL LOG RESET",
            "CLIENT KILL x",
            "CLIENT PAUSE 1",
            "CLIENT UNPAUSE",
            "CLIENT NO-EVICT on",
            "SLOWLOG RESET",
            "LATENCY RESET",
            "MEMORY PURGE",
            "MODULE LOAD x",
            "MODULE UNLOAD x",
            "CLUSTER RESET",
            "CLUSTER FAILOVER",
            "SWAPDB 0 1",
            "FLUSHALL",
            "FLUSHDB",
        ] {
            let command = crate::command::parse(text).unwrap().as_written();
            assert!(permit(&command, false).is_err(), "{text}");
            assert!(permit(&command, true).is_ok(), "{text}");
        }
    }
}
