//! A Redis Cluster's redirects. A node that does not hold a command's key runs nothing and names
//! the node that does, so sending the command there is safe for a write as well.

use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;

use crate::MAX_REPLY_BYTES;
use crate::address::Address;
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
/// The advice for the error codes of a cluster that name no other node.
const ADVICE: [(&str, &str); 3] = [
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
    slot: u16,
    /// Empty when the node does not know its own address: the host it was reached at is meant.
    host: String,
    port: u16,
}

impl Redirect {
    /// The redirect `reply` is, if it is one.
    pub fn read(reply: &Reply) -> Option<Self> {
        let Reply::Error(error) = reply else {
            return None;
        };
        let mut words = error.split_whitespace();
        let ask = match words.next()? {
            MOVED => false,
            ASK => true,
            _ => return None,
        };
        let slot = words.next()?.parse().ok()?;
        // An IPv6 host is written without brackets, so the last colon is the port's.
        let (host, port) = words.next()?.rsplit_once(':')?;
        let port = port.parse().ok()?;
        words.next().is_none().then(|| Self {
            ask,
            slot,
            host: host.to_owned(),
            port,
        })
    }

    /// Where the redirect points: the node `from` with another host and port. The login, the TLS
    /// and the database stay, because the cluster is one server to the connection that names it.
    pub fn address(&self, from: &Address) -> Result<Address, PremanError> {
        if self.host == UNKNOWN_HOST || self.port == 0 {
            return Err(PremanError::new(format!(
                "the cluster node at {} names no address for slot {}",
                from.authority(),
                self.slot
            ))
            .with_exit_code(Exit::Business)
            .with_details([
                format!("it answered: {self}"),
                "the nodes must announce an address, with cluster-announce-ip or cluster-announce-hostname, and a port".to_owned(),
                NOT_RUN.to_owned(),
            ]));
        }
        let mut address = from.clone();
        if !self.host.is_empty() {
            address.host.clone_from(&self.host);
        }
        address.port = self.port;
        Ok(address)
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
        PremanError::new(format!(
            "the cluster sent the command on more than {MAX_REDIRECTS} times"
        ))
        .with_exit_code(Exit::Business)
        .with_details([
            format!("the node at {} answered: {self}", from.authority()),
            "the nodes do not agree on who holds the slot, as after a failover: run the request again in a moment"
                .to_owned(),
            NOT_RUN.to_owned(),
        ])
    }
}

impl std::fmt::Display for Redirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = if self.ask { ASK } else { MOVED };
        write!(f, "{code} {} {}:{}", self.slot, self.host, self.port)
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
        Redirect::read(&Reply::Error(error.to_owned()))
    }

    fn from(url: &str) -> Address {
        Address::parse(&ResolvedUrl::literal(url)).unwrap()
    }

    #[test]
    fn given_a_redirect_when_followed_then_only_the_host_and_the_port_change() {
        let first = from("rediss://app:hunter2@cache.example:7000/2");
        let next = read("MOVED 3999 10.0.0.5:6381")
            .unwrap()
            .address(&first)
            .unwrap();
        assert_eq!(
            next,
            Address {
                host: "10.0.0.5".into(),
                port: 6381,
                ..first
            }
        );
    }

    #[test]
    fn given_a_redirect_without_a_host_when_followed_then_the_host_stays() {
        let next = read("ASK 1 :6381")
            .unwrap()
            .address(&from("redis://cache.example:7000"))
            .unwrap();
        assert_eq!(next.authority(), "cache.example:6381");
    }

    #[test]
    fn given_an_ipv6_node_when_followed_then_the_last_colon_starts_the_port() {
        let next = read("MOVED 1 2001:db8::5:6381")
            .unwrap()
            .address(&from("redis://cache.example"))
            .unwrap();
        assert_eq!(next.authority(), "[2001:db8::5]:6381");
    }

    #[test]
    fn given_a_node_without_an_address_when_followed_then_the_error_says_so() {
        for redirect in ["MOVED 1 ?:6381", "MOVED 1 10.0.0.5:0"] {
            let error = read(redirect)
                .unwrap()
                .address(&from("redis://cache.example"))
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
        assert_eq!(Redirect::read(&Reply::Status("MOVED 1 a:1".into())), None);
    }
}
