//! Logging in to a MySQL family server, past two faults of the driver.
//!
//! `mysql_async` does not skip the host of a certificate when it is asked to, as `VERIFY_CA` does: it
//! no longer knows rustls's error for it. A release that does lets [`UNCHECKED_HOST`] go, and not the
//! two logins of [`logins`].
//!
//! It also panics when a server asks for MariaDB's `parsec` login and there is no password.
//! That is not a rare case: a server with a `parsec` account asks unknown users for it too, and a
//! password is empty as soon as the variable that holds it is not set. Upstream has no fix yet.

use std::cell::Cell;
use std::future::{Future as _, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook};
use std::pin::pin;
use std::sync::Once;
use std::task::Poll;

use mysql_async::{Conn, Error, IoError, Opts, OptsBuilder, SslOpts};
use rustls::CertificateError;

/// The password that makes the same `parsec` key as an empty one: the key comes from an HMAC, which
/// fills a short password up with zero bytes.
const PARSEC_EMPTY_PASSWORD: &str = "\0";
/// "Access denied for user", which says whether a password was used.
const ACCESS_DENIED_CODE: u16 = 1045;

/// The host name to log in with when the certificate's own is not to be checked: the driver skips
/// the check for this one. That is the last check of a certificate, so rustls has been through the
/// chain, the dates and the signature by then.
const UNCHECKED_HOST: &str = "NotValidForName.invalid";

thread_local! {
    /// Whether this thread is in a login whose panic is caught, and so not worth a report.
    static PANIC_IS_CAUGHT: Cell<bool> = const { Cell::new(false) };
}

/// A connection to the server, or the server's reason for refusing it.
pub(crate) async fn log_in(opts: &Opts) -> Result<Conn, Error> {
    let (first, for_any_host) = logins(opts);
    match (answer_password(&first).await, for_any_host) {
        (Err(error), Some(second)) if is_for_another_host(&error) => answer_password(&second).await,
        (answer, _) => answer,
    }
}

/// The login to try, and the one to try when the certificate turns out to be for another host. The
/// first checks the host whenever it checks the certificate, even when `opts` asks to skip that: it
/// trusts the public authorities too, and anybody can get a certificate from those. It also names
/// the real host, for a proxy that routes by it.
///
/// Only the second skips the host, and it trusts nothing but the authority the user named; without
/// one there is no second. That split has to stay when the driver can skip a host by itself.
pub(crate) fn logins(opts: &Opts) -> (Opts, Option<Opts>) {
    let Some(ssl) = opts
        .ssl_opts()
        .filter(|ssl| ssl.skip_domain_validation() && !ssl.accept_invalid_certs())
    else {
        return (opts.clone(), None);
    };
    let with = |ssl: SslOpts| Opts::from(OptsBuilder::from_opts(opts.clone()).ssl_opts(Some(ssl)));
    let first = with(ssl.clone().with_danger_skip_domain_validation(false));
    let for_any_host = (!ssl.root_certs().is_empty()).then(|| {
        with(
            ssl.clone()
                .with_disable_built_in_roots(true)
                .with_danger_tls_hostname_override(Some(UNCHECKED_HOST)),
        )
    });
    (first, for_any_host)
}

fn is_for_another_host(error: &Error) -> bool {
    let Error::Io(IoError::Io(error)) = error else {
        return false;
    };
    matches!(
        error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        ))
    )
}

async fn answer_password(opts: &Opts) -> Result<Conn, Error> {
    if opts.pass().is_some_and(|password| !password.is_empty()) {
        return Conn::new(opts.clone()).await;
    }
    if let Some(answer) = without_panic(opts).await {
        return answer;
    }
    let same_key = OptsBuilder::from_opts(opts.clone()).pass(Some(PARSEC_EMPTY_PASSWORD));
    Conn::new(same_key).await.map_err(|mut error| {
        if let Error::Server(refused) = &mut error
            && refused.code == ACCESS_DENIED_CODE
        {
            refused.message = refused
                .message
                .replace("(using password: YES)", "(using password: NO)");
        }
        error
    })
}

/// A login that is `None` when the driver panicked in it.
async fn without_panic(opts: &Opts) -> Option<Result<Conn, Error>> {
    keep_caught_panics_quiet();
    let mut login = pin!(Conn::new(opts.clone()));
    poll_fn(move |context| {
        PANIC_IS_CAUGHT.set(true);
        let polled = catch_unwind(AssertUnwindSafe(|| login.as_mut().poll(context)));
        PANIC_IS_CAUGHT.set(false);
        match polled {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(answer)) => Poll::Ready(Some(answer)),
            Err(_) => Poll::Ready(None),
        }
    })
    .await
}

/// The program's own panic report stays in place for every other panic.
fn keep_caught_panics_quiet() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let report = take_hook();
        set_hook(Box::new(move |panic| {
            if !PANIC_IS_CAUGHT.get() {
                report(panic);
            }
        }));
    });
}
