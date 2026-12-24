//! A Redis Cluster's redirects. A node that does not hold a command's key runs nothing and names
//! the node that does, so sending the command there is safe for a write as well.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;

use crate::MAX_REPLY_BYTES;
use crate::address::{Address, Secrets};
use crate::classify::{Access, classify};
use crate::client::{Connection, code_of};
use crate::command::Command;
use crate::reply::Reply;

/// How many nodes a command may be sent on to. The first one named holds the key, and a slot that
/// is being moved adds one more; past this the nodes do not agree on who holds it.
pub(crate) const MAX_REDIRECTS: usize = 5;
const MOVED: &str = "MOVED";
const ASK: &str = "ASK";
/// What a node writes for a host it was told to announce by name and has no name for.
const UNKNOWN_HOST: &str = "?";
const NOT_RUN: &str = "the command has not run";
const MAY_HAVE_RUN: &str = "the script may have run, because a script can return such an error itself: look at its keys before you send it again; while a slot is being moved, name another node in the connection or wait until the move ends";
const UNREADABLE: &str = "the server is one node of a Redis Cluster, and it names the node that holds the key in a way preman cannot read: connect to that node";
/// The advice for the error codes of a cluster. A redirect is only an error reply when preman
/// cannot read it.
const ADVICE: [(&str, &str); 5] = [
    (MOVED, UNREADABLE),
    (ASK, UNREADABLE),
    (
        "CROSSSLOT",
        "on a Redis Cluster every key of a command must be in one slot: give the keys the same {hash tag}, as in {user1}:name and {user1}:mail",
    ),
    (
        "CLUSTERDOWN",
        "the cluster has no node that serves this slot now: CLUSTER INFO and CLUSTER NODES show its state",
    ),
    (
        "TRYAGAIN",
        "the slot is being moved and its keys are on two nodes: run the request again in a moment",
    ),
];

/// `MOVED 3999 10.0.0.5:6381`, or `ASK`, which is for this one command while the slot is moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Redirect {
    ask: bool,
    /// Empty when the node does not know its own address: the host it was reached at is meant.
    host: String,
    port: u16,
    /// The slot and the node's whole answer as they may be shown. Every word is the server's own,
    /// so any of them can repeat a password.
    slot: String,
    answer: String,
    /// The command is a script, which can write and then return this error itself.
    script: bool,
}

impl Redirect {
    /// The redirect `reply` is, if it is one, for `command`.
    pub fn read(reply: &Reply, command: &Command, secrets: &Secrets) -> Option<Self> {
        let Reply::Error(error) = reply else {
            return None;
        };
        let mut words = error.split_whitespace();
        let code = words.next()?;
        let ask = match code {
            MOVED => false,
            ASK => true,
            _ => return None,
        };
        let slot = words.next()?;
        slot.parse::<u16>().ok()?;
        // An IPv6 host is written without brackets, so the last colon is the port's.
        let place = words.next()?;
        let (host, port) = place.rsplit_once(':')?;
        let port = port.parse().ok()?;
        words.next().is_none().then(|| Self {
            ask,
            host: host.to_owned(),
            port,
            slot: secrets.hide(slot),
            answer: format!("{code} {}", secrets.hide(&format!("{slot} {place}"))),
            script: classify(command) == Access::Script,
        })
    }

    /// Where the redirect points: the node `from` with another host and port. The login, the TLS
    /// and the database stay, because the cluster is one server to the connection that names it.
    pub fn address(&self, from: &Address, secrets: &Secrets) -> Result<Address, PremanError> {
        if self.host == UNKNOWN_HOST || self.port == 0 {
            return Err(self.stopped(
                format!(
                    "the cluster node at {} names no address for slot {}",
                    from.authority(),
                    self.slot
                ),
                "the nodes must announce an address, with cluster-announce-ip or cluster-announce-hostname, and a port",
            ));
        }
        let host = if self.host.is_empty() {
            &from.host
        } else {
            &self.host
        };
        Ok(from.announced_at(host, self.port, secrets))
    }

    /// Whether the redirect leads to a node that has had the command, as `is_there` tells of one.
    /// The last of `tried` is the one that answered, and no node sends a command to itself. An
    /// earlier one may be named again while the nodes disagree, but a script has run there.
    pub fn goes_back(&self, tried: &[Node], is_there: impl Fn(&Node) -> bool) -> bool {
        let sent_once = if self.script { tried.len() } else { 1 };
        tried.iter().rev().take(sent_once).any(is_there)
    }

    /// The error of a redirect that [goes back](Self::goes_back), given by the node `from`.
    pub fn went_back(&self, from: &Address) -> PremanError {
        self.stopped(
            format!(
                "the node at {} sends the command to a node that has already answered it",
                from.authority()
            ),
            "the nodes of a cluster must each announce an address of their own: check cluster-announce-ip and cluster-announce-port",
        )
    }

    /// Connects to the node at `address`, as the first one was, ready for the command.
    pub async fn follow(
        &self,
        address: &Address,
        certs: &TlsCertOptions,
    ) -> Result<Connection, PremanError> {
        let mut connection = Connection::open(address, certs, MAX_REPLY_BYTES).await?;
        if self.ask {
            connection.ask(address).await?;
        }
        Ok(connection)
    }

    /// `error`, met on the way to `address`, with where the address came from.
    pub fn explain(&self, error: PremanError, from: &Address, address: &Address) -> PremanError {
        let mut details = error.details.clone();
        details.push(format!(
            "the cluster node at {} announces {} for slot {}, and preman connects to no other address",
            from.authority(),
            address.authority(),
            self.slot
        ));
        if error.exit_code == Exit::Transport {
            details.push(
                "an address inside Docker, behind NAT or in a private network may not be reachable from here: set cluster-announce-ip and cluster-announce-port on the nodes to one that is"
                    .to_owned(),
            );
            if address.tls {
                details.push(
                    "with TLS the certificate must name the announced address: from Redis 7 on, cluster-announce-hostname with cluster-preferred-endpoint-type hostname announces a name"
                        .to_owned(),
                );
            }
        }
        details.push(self.outcome().to_owned());
        error.with_details(details)
    }

    /// The error of a command sent on [`MAX_REDIRECTS`] times that `from` sends on once more.
    pub fn too_many(&self, from: &Address) -> PremanError {
        self.stopped(
            format!(
                "the cluster sent the command on more than {MAX_REDIRECTS} times, last from the node at {}",
                from.authority()
            ),
            "the nodes do not agree on who holds the slot, as after a failover: run the request again in a moment",
        )
    }

    /// The error of a redirect that is not followed. The advice is for a node's own redirect; a
    /// script that may have returned it is told what matters more.
    fn stopped(&self, message: String, advice: &str) -> PremanError {
        let mut details = vec![format!("it answered: {}", self.answer)];
        if !self.script {
            details.push(advice.to_owned());
        }
        details.push(self.outcome().to_owned());
        PremanError::new(message)
            .with_exit_code(Exit::Business)
            .with_details(details)
    }

    fn outcome(&self) -> &'static str {
        if self.script { MAY_HAVE_RUN } else { NOT_RUN }
    }
}

/// A node that has answered the command.
pub(crate) struct Node {
    pub address: Address,
    pub peer: Option<SocketAddr>,
}

impl Node {
    /// Whether `address` is written as this node's.
    pub fn is_named(&self, address: &Address) -> bool {
        self.address.port == address.port && self.address.host.eq_ignore_ascii_case(&address.host)
    }

    /// Whether `address` led to where this node is: `localhost` and `127.0.0.1` are one. With TLS
    /// a proxy can have many nodes behind one address and tell them apart by the name.
    pub fn is_reached(&self, address: &Address, peer: Option<SocketAddr>) -> bool {
        !address.tls && peer.is_some() && peer.map(one_loopback) == self.peer.map(one_loopback)
    }
}

/// `::1` as `127.0.0.1`: a local server listens on both, and `localhost` leads to either.
fn one_loopback(peer: SocketAddr) -> SocketAddr {
    match peer.ip().to_canonical() {
        IpAddr::V6(Ipv6Addr::LOCALHOST) => SocketAddr::from((Ipv4Addr::LOCALHOST, peer.port())),
        ip => SocketAddr::from((ip, peer.port())),
    }
}

/// `reply` without the passwords in a `MOVED` or an `ASK` that preman could not read.
pub(crate) fn without_secrets(reply: Reply, secrets: &Secrets) -> Reply {
    match reply {
        Reply::Error(error) => {
            let code = code_of(&error);
            Reply::Error(match error.split_once(code) {
                Some((_, rest)) if [MOVED, ASK].contains(&code) => {
                    format!("{code}{}", secrets.hide(rest))
                }
                _ => error,
            })
        }
        reply => reply,
    }
}

/// What to do about an error reply only a cluster gives.
pub(crate) fn advice(error: &str) -> Option<&'static str> {
    let code = code_of(error);
    ADVICE
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, advice)| *advice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::ResolvedUrl;

    fn read_for(error: &str, command: &str) -> Option<Redirect> {
        let command = crate::parse(command).unwrap().as_written();
        Redirect::read(&Reply::Error(error.to_owned()), &command, &no_secrets())
    }

    fn read(error: &str) -> Option<Redirect> {
        read_for(error, "GET k")
    }

    fn no_secrets() -> Secrets {
        Secrets::new(Vec::new())
    }

    fn node(url: &str, peer: Option<&str>) -> Node {
        Node {
            address: from(url),
            peer: peer.map(|peer| peer.parse().unwrap()),
        }
    }

    fn from(url: &str) -> Address {
        Address::parse(&ResolvedUrl::literal(url)).unwrap()
    }

    #[test]
    fn given_a_redirect_when_followed_then_only_the_host_and_the_port_change() {
        let first = from("rediss://app:hunter2@cache.example:7000/2");
        let next = read("MOVED 3999 10.0.0.5:6381")
            .unwrap()
            .address(&first, &no_secrets())
            .unwrap();
        assert_eq!((next.host.as_str(), next.port), ("10.0.0.5", 6381));
        assert_eq!(
            (next.tls, next.user, next.password, next.database),
            (first.tls, first.user, first.password, first.database)
        );
    }

    #[test]
    fn given_a_redirect_without_a_host_when_followed_then_the_host_stays() {
        let next = read("ASK 1 :6381")
            .unwrap()
            .address(&from("redis://cache.example:7000"), &no_secrets())
            .unwrap();
        assert_eq!(next.authority(), "cache.example:6381");
    }

    #[test]
    fn given_an_ipv6_node_when_followed_then_the_last_colon_starts_the_port() {
        let next = read("MOVED 1 2001:db8::5:6381")
            .unwrap()
            .address(&from("redis://cache.example"), &no_secrets())
            .unwrap();
        assert_eq!(next.authority(), "[2001:db8::5]:6381");
    }

    #[test]
    fn given_a_node_without_an_address_when_followed_then_the_error_says_so() {
        for redirect in ["MOVED 1 ?:6381", "MOVED 1 10.0.0.5:0"] {
            let error = read(redirect)
                .unwrap()
                .address(&from("redis://cache.example"), &no_secrets())
                .unwrap_err();
            assert_eq!(
                error.message,
                "the cluster node at cache.example:6379 names no address for slot 1"
            );
            assert_eq!(error.details[0], format!("it answered: {redirect}"));
        }
    }

    #[test]
    fn given_words_that_are_no_redirect_when_read_then_there_is_none() {
        for error in [
            "ERR MOVED 1 a:1",
            "MOVED",
            "MOVED 1",
            "MOVED 1 a",
            "MOVED x a:1",
            "MOVED 1 a:99999",
            "MOVED 1 a:1 and more",
            "TRYAGAIN Multiple keys request during rehashing of slot",
        ] {
            assert_eq!(read(error), None, "{error}");
        }
        let get = crate::parse("GET k").unwrap().as_written();
        let status = Reply::Status("MOVED 1 a:1".into());
        assert_eq!(Redirect::read(&status, &get, &no_secrets()), None);
    }

    #[test]
    fn given_a_node_tried_earlier_when_named_again_then_only_a_script_goes_back() {
        let tried = [
            node("redis://a.example", None),
            node("redis://b.example", None),
        ];
        let goes_back = |command: &str, url: &str| {
            let next = from(url);
            read_for("MOVED 1 x:1", command)
                .unwrap()
                .goes_back(&tried, |node| node.is_named(&next))
        };
        assert!(goes_back("GET k", "redis://B.example"), "itself");
        assert!(!goes_back("GET k", "redis://a.example"));
        assert!(!goes_back("GET k", "redis://b.example:6380"));
        for script in [
            "EVAL x 1 k",
            "EVALSHA x 1 k",
            "FCALL f 1 k",
            "EVAL_RO x 1 k",
            "EVALSHA_RO x 1 k",
            "FCALL_RO f 1 k",
        ] {
            assert!(goes_back(script, "redis://a.example"), "{script}");
            assert!(!goes_back(script, "redis://c.example"), "{script}");
        }
    }

    #[test]
    fn given_another_name_for_a_node_when_reached_then_it_is_known_by_where_it_led() {
        let here = |url: &str, peer: &str, next: &str, next_peer: &str| {
            node(url, Some(peer)).is_reached(&from(next), Some(next_peer.parse().unwrap()))
        };
        let (name, number) = ("redis://localhost:7000", "redis://127.0.0.1:7000");
        assert!(here(name, "127.0.0.1:7000", number, "127.0.0.1:7000"));
        assert!(here(name, "[::1]:7000", number, "127.0.0.1:7000"));
        assert!(!here(name, "127.0.0.1:7000", number, "127.0.0.1:7001"));
        // Behind one TLS proxy the nodes share an address.
        let (first, second) = ("rediss://a.example", "rediss://b.example");
        assert!(!here(first, "10.0.0.5:6379", second, "10.0.0.5:6379"));
        assert!(!node(name, None).is_reached(&from(number), None));
    }
}
