//! A Redis Cluster's redirects. A node that does not hold a command's key runs nothing and names
//! the node that does, so sending the command there is safe for a write as well.

use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;

use crate::MAX_REPLY_BYTES;
use crate::address::{Address, Secrets};
use crate::client::{Connection, code_of};
use crate::reply::Reply;

/// How many nodes a command may be sent on to. The first one named holds the key, and a slot that
/// is being moved adds one more; past this the nodes do not agree on who holds it.
pub(crate) const MAX_REDIRECTS: usize = 5;
const MOVED: &str = "MOVED";
const ASK: &str = "ASK";
/// What a node writes for a host it was told to announce by name and has no name for.
const UNKNOWN_HOST: &str = "?";
const NOT_RUN: &str = "the command has not run";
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
}

impl Redirect {
    /// The redirect `reply` is, if it is one.
    pub fn read(reply: &Reply, secrets: &Secrets) -> Option<Self> {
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
        details.push(NOT_RUN.to_owned());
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

    /// The error of a redirect that is not followed.
    fn stopped(&self, message: String, advice: &str) -> PremanError {
        PremanError::new(message)
            .with_exit_code(Exit::Business)
            .with_details([
                format!("it answered: {}", self.answer),
                advice.to_owned(),
                NOT_RUN.to_owned(),
            ])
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

    fn read(error: &str) -> Option<Redirect> {
        Redirect::read(&Reply::Error(error.to_owned()), &no_secrets())
    }

    fn no_secrets() -> Secrets {
        Secrets::new(Vec::new())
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
        let status = Reply::Status("MOVED 1 a:1".into());
        assert_eq!(Redirect::read(&status, &no_secrets()), None);
    }
}
