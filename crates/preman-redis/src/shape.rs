//! A RESP2 reply in the kinds RESP3 would have given it. RESP2 has no map, set or double: a server
//! before Redis 6 answers `HGETALL` with a flat list and `ZSCORE` with text, and only the command
//! says which it is. Read back here, a request answers the same on every version, for a script, an
//! example and the window alike.

use crate::command::Command;
use crate::reply::Reply;

/// Where the options of a sorted set range start: `ZRANGE key start stop WITHSCORES`.
const RANGE_OPTIONS: usize = 4;
const WITH_SCORES: &str = "WITHSCORES";
/// The words of `ZPOPMIN key` and `SPOP key`; one more is the count.
const POP_WORDS: usize = 2;

/// `reply` as RESP3 writes it. A `truncated` list may have lost the other half of its last pair,
/// and that half goes too, as the decoder does with a RESP3 map. The text the reply was cut in is
/// never read as a number, because the start of one is another number.
pub(crate) fn shaped(reply: Reply, command: &Command, truncated: bool) -> Reply {
    let counted = command.arguments.len() > POP_WORDS;
    let scored =
        || (RANGE_OPTIONS..command.arguments.len()).any(|index| command.word(index) == WITH_SCORES);
    match (command.word(0).as_str(), command.word(1).as_str()) {
        ("HGETALL", _) | ("CONFIG", "GET") | ("XINFO", "STREAM") => map(reply, truncated),
        ("MEMORY", "STATS") => match map(reply, truncated) {
            // `db.0` holds the overhead of one database, a map of its own.
            Reply::Map(pairs) => Reply::Map(
                pairs
                    .into_iter()
                    .map(|(name, value)| match value {
                        Reply::Array(_) => (name, map(value, truncated)),
                        // Its ratios and percentages.
                        value if truncated => (name, value),
                        value => (name, score(value)),
                    })
                    .collect(),
            ),
            reply => reply,
        },
        ("XINFO", "GROUPS" | "CONSUMERS") => match reply {
            Reply::Array(items) => {
                Reply::Array(items.into_iter().map(|item| map(item, truncated)).collect())
            }
            reply => reply,
        },
        ("SMEMBERS" | "SINTER" | "SUNION" | "SDIFF", _) => set(reply),
        ("SPOP", _) if counted => set(reply),
        ("ZRANGE" | "ZREVRANGE" | "ZRANGEBYSCORE" | "ZREVRANGEBYSCORE", _) if scored() => {
            members(reply, truncated)
        }
        ("ZPOPMIN" | "ZPOPMAX", _) if counted => members(reply, truncated),
        ("ZPOPMIN" | "ZPOPMAX", _) => score_at(1, reply, truncated),
        // The key comes first.
        ("BZPOPMIN" | "BZPOPMAX", _) => score_at(2, reply, truncated),
        // `ZADD key INCR score member` answers with the new score, any other `ZADD` with a count.
        ("ZSCORE" | "ZINCRBY" | "ZADD", _) if !truncated => score(reply),
        ("XREAD" | "XREADGROUP", _) => streams(reply, truncated),
        _ => reply,
    }
}

/// The pairs of a flat list, or the list again when it has none to give.
fn pairs(items: Vec<Reply>, truncated: bool) -> Result<Vec<(Reply, Reply)>, Vec<Reply>> {
    if items.len() % 2 == 1 && !truncated {
        return Err(items);
    }
    let mut items = items.into_iter();
    Ok(std::iter::from_fn(|| items.next().zip(items.next())).collect())
}

fn map(reply: Reply, truncated: bool) -> Reply {
    match reply {
        Reply::Array(items) => pairs(items, truncated).map_or_else(Reply::Array, Reply::Map),
        reply => reply,
    }
}

fn set(reply: Reply) -> Reply {
    match reply {
        Reply::Array(items) => Reply::Set(items),
        reply => reply,
    }
}

/// A score, or any double, which RESP2 writes as text.
fn score(reply: Reply) -> Reply {
    match reply.text().and_then(|text| text.parse().ok()) {
        Some(number) => Reply::Double(number),
        None => reply,
    }
}

/// `member, score, member, score` as a list of each member with its score.
fn members(reply: Reply, truncated: bool) -> Reply {
    let Reply::Array(mut items) = reply else {
        return reply;
    };
    // The list ends in the score it was cut in, or in a member, which has no score to go with.
    if truncated && items.len() % 2 == 0 {
        items.pop();
    }
    match pairs(items, truncated) {
        Ok(pairs) => Reply::Array(
            pairs
                .into_iter()
                .map(|(member, number)| Reply::Array(vec![member, score(number)]))
                .collect(),
        ),
        Err(items) => Reply::Array(items),
    }
}

/// One popped member: a list whose item at `index` is its score. A cut reply that got that far was
/// cut in it.
fn score_at(index: usize, reply: Reply, truncated: bool) -> Reply {
    let Reply::Array(mut items) = reply else {
        return reply;
    };
    if truncated {
        items.truncate(index);
    } else if let Some(item) = items.get_mut(index) {
        *item = score(std::mem::replace(item, Reply::Null));
    }
    Reply::Array(items)
}

/// `[[name, entries], ...]` as each stream's entries under its name.
fn streams(reply: Reply, truncated: bool) -> Reply {
    let Reply::Array(items) = reply else {
        return reply;
    };
    let is_pair = |item: &Reply| matches!(item, Reply::Array(pair) if pair.len() == 2);
    if !truncated && !items.iter().all(is_pair) {
        return Reply::Array(items);
    }
    Reply::Map(
        items
            .into_iter()
            .filter(is_pair)
            .filter_map(|item| match item {
                Reply::Array(pair) => {
                    let mut pair = pair.into_iter();
                    pair.next().zip(pair.next())
                }
                _ => None,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn command(text: &str) -> Command {
        Command {
            arguments: text
                .split(' ')
                .map(|word| word.as_bytes().to_vec())
                .collect(),
        }
    }

    fn bulk(text: &str) -> Reply {
        Reply::Bulk(text.as_bytes().to_vec())
    }

    fn list(words: &str) -> Reply {
        Reply::Array(words.split_whitespace().map(bulk).collect())
    }

    fn typed(reply: Reply, text: &str) -> Value {
        shaped(reply, &command(text), false).typed()
    }

    fn pair(name: &str, value: Reply) -> (Reply, Reply) {
        (bulk(name), value)
    }

    #[test]
    fn given_a_flat_hash_when_shaped_then_it_is_a_map() {
        for text in ["HGETALL h", "hgetall h", "CONFIG GET *", "XINFO STREAM s"] {
            assert_eq!(
                shaped(list("a 1 b 2"), &command(text), false),
                Reply::Map(vec![pair("a", bulk("1")), pair("b", bulk("2"))]),
                "{text}"
            );
        }
        assert_eq!(
            shaped(list(""), &command("HGETALL h"), false),
            Reply::Map(Vec::new())
        );
    }

    #[test]
    fn given_nested_flat_hashes_when_shaped_then_each_is_a_map() {
        let one = Reply::Map(vec![pair("name", bulk("g"))]);
        for text in ["XINFO GROUPS s", "XINFO CONSUMERS s g"] {
            assert_eq!(
                shaped(Reply::Array(vec![list("name g")]), &command(text), false),
                Reply::Array(vec![one.clone()]),
                "{text}"
            );
        }
        let stats = Reply::Array(vec![
            bulk("keys.count"),
            Reply::Integer(1),
            bulk("db.0"),
            list("name g"),
            bulk("fragmentation"),
            bulk("1.25"),
        ]);
        assert_eq!(
            shaped(stats, &command("MEMORY STATS"), false),
            Reply::Map(vec![
                pair("keys.count", Reply::Integer(1)),
                pair("db.0", one),
                pair("fragmentation", Reply::Double(1.25)),
            ])
        );
    }

    #[test]
    fn given_a_list_of_members_when_shaped_then_only_a_set_command_makes_it_a_set() {
        for text in [
            "SMEMBERS s",
            "SINTER s t",
            "SUNION s t",
            "SDIFF s t",
            "SPOP s 2",
        ] {
            assert_eq!(
                shaped(list("a b"), &command(text), false),
                Reply::Set(vec![bulk("a"), bulk("b")]),
                "{text}"
            );
        }
        for text in [
            "LRANGE l 0 -1",
            "SRANDMEMBER s 2",
            "HKEYS h",
            "ZRANGE z 0 -1",
        ] {
            assert_eq!(
                shaped(list("a b"), &command(text), false),
                list("a b"),
                "{text}"
            );
        }
        assert_eq!(shaped(bulk("a"), &command("SPOP s"), false), bulk("a"));
    }

    #[test]
    fn given_a_sorted_set_when_shaped_then_its_scores_are_numbers_beside_their_members() {
        for text in [
            "ZRANGE z 0 -1 withscores",
            "ZREVRANGE z 0 -1 WITHSCORES",
            "ZRANGEBYSCORE z 1 9 WITHSCORES",
            "ZREVRANGEBYSCORE z 9 1 LIMIT 0 5 WITHSCORES",
            "ZPOPMIN z 2",
            "ZPOPMAX z 2",
        ] {
            assert_eq!(
                typed(list("one 1 two 2.5"), text),
                json!([["one", 1.0], ["two", 2.5]]),
                "{text}"
            );
        }
        assert_eq!(typed(list(""), "ZRANGE z 0 -1 WITHSCORES"), json!([]));
        // A key, and not the option, named like it.
        assert_eq!(
            typed(list("a b"), "ZRANGE WITHSCORES 0 -1"),
            json!(["a", "b"])
        );
        for text in ["ZPOPMIN z", "ZPOPMAX z"] {
            assert_eq!(typed(list("one 1"), text), json!(["one", 1.0]), "{text}");
            assert_eq!(typed(list(""), text), json!([]), "{text}");
        }
        for text in ["BZPOPMIN z 1", "BZPOPMAX z 1"] {
            // The key and the member can look like scores.
            assert_eq!(typed(list("7 8 1"), text), json!(["7", "8", 1.0]), "{text}");
        }
    }

    #[test]
    fn given_a_score_when_shaped_then_it_is_a_number() {
        for text in ["ZSCORE z a", "ZINCRBY z 1 a", "ZADD z INCR 1 a"] {
            assert_eq!(
                shaped(bulk("2.5"), &command(text), false),
                Reply::Double(2.5),
                "{text}"
            );
        }
        assert_eq!(
            shaped(bulk("-inf"), &command("ZSCORE z a"), false),
            Reply::Double(f64::NEG_INFINITY)
        );
        assert_eq!(
            shaped(Reply::Null, &command("ZSCORE z a"), false),
            Reply::Null
        );
        assert_eq!(
            shaped(Reply::Integer(1), &command("ZADD z 1 a"), false),
            Reply::Integer(1)
        );
        assert_eq!(shaped(bulk("2.5"), &command("GET a"), false), bulk("2.5"));
    }

    #[test]
    fn given_streams_when_shaped_then_their_entries_are_under_their_names() {
        let entries = Reply::Array(vec![Reply::Array(vec![bulk("1-0"), list("a 1")])]);
        let read = Reply::Array(vec![Reply::Array(vec![bulk("s"), entries.clone()])]);
        for text in ["XREAD STREAMS s 0", "XREADGROUP GROUP g c STREAMS s >"] {
            assert_eq!(
                shaped(read.clone(), &command(text), false),
                Reply::Map(vec![pair("s", entries.clone())]),
                "{text}"
            );
        }
        assert_eq!(
            shaped(Reply::Null, &command("XREAD STREAMS s 0"), false),
            Reply::Null
        );
    }

    #[test]
    fn given_a_reply_cut_in_a_pair_when_shaped_then_the_half_goes() {
        let one = Reply::Map(vec![pair("a", bulk("1"))]);
        assert_eq!(shaped(list("a 1 b"), &command("HGETALL h"), true), one);
        assert_eq!(
            shaped(list("a 1 b"), &command("HGETALL h"), false),
            list("a 1 b")
        );
        let read = Reply::Array(vec![Reply::Array(vec![bulk("s"), list("")]), list("t")]);
        assert_eq!(
            shaped(read, &command("XREAD STREAMS s t 0 0"), true),
            Reply::Map(vec![pair("s", list(""))])
        );
    }

    #[test]
    fn given_a_reply_cut_in_a_score_when_shaped_then_no_wrong_number_shows() {
        let cut = |words: &str, text: &str| shaped(list(words), &command(text), true).typed();
        for text in ["ZRANGE z 0 -1 WITHSCORES", "ZPOPMIN z 2"] {
            assert_eq!(
                cut("one 1 two 12345", text),
                json!([["one", 1.0]]),
                "{text}"
            );
            // Cut in the member: the score before it is whole.
            assert_eq!(cut("one 1 tw", text), json!([["one", 1.0]]), "{text}");
        }
        assert_eq!(cut("one 12345", "ZPOPMIN z"), json!(["one"]));
        assert_eq!(cut("12", "ZPOPMIN z"), json!(["12"]));
        assert_eq!(cut("z one 12345", "BZPOPMIN z 1"), json!(["z", "one"]));
        assert_eq!(cut("z 12", "BZPOPMIN z 1"), json!(["z", "12"]));
        for text in ["ZSCORE z a", "ZINCRBY z 1 a", "ZADD z INCR 1 a"] {
            assert_eq!(
                shaped(bulk("12"), &command(text), true),
                bulk("12"),
                "{text}"
            );
        }
        assert_eq!(
            shaped(list("fragmentation 1.2"), &command("MEMORY STATS"), true),
            Reply::Map(vec![pair("fragmentation", bulk("1.2"))])
        );
    }

    #[test]
    fn given_an_error_when_shaped_then_it_stays() {
        let error = Reply::Error("WRONGTYPE no".to_owned());
        for text in ["HGETALL a", "SMEMBERS a", "ZSCORE a b", "XREAD STREAMS a 0"] {
            assert_eq!(
                shaped(error.clone(), &command(text), false),
                error,
                "{text}"
            );
        }
    }
}
