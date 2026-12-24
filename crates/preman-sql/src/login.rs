//! Logging in to a MySQL family server, past one fault of the driver.
//!
//! `mysql_async` panics when a server asks for MariaDB's `parsec` login and there is no password.
//! That is not a rare case: a server with a `parsec` account asks unknown users for it too, and a
//! password is empty as soon as the variable that holds it is not set. Upstream has no fix yet.

use std::cell::Cell;
use std::future::{Future as _, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook};
use std::pin::pin;
use std::sync::Once;
use std::task::Poll;

use mysql_async::{Conn, Error, Opts, OptsBuilder};

/// The password that makes the same `parsec` key as an empty one: the key comes from an HMAC, which
/// fills a short password up with zero bytes.
const PARSEC_EMPTY_PASSWORD: &str = "\0";
/// "Access denied for user", which says whether a password was used.
const ACCESS_DENIED_CODE: u16 = 1045;

thread_local! {
    /// Whether this thread is in a login whose panic is caught, and so not worth a report.
    static PANIC_IS_CAUGHT: Cell<bool> = const { Cell::new(false) };
}

/// A connection to the server, or the server's reason for refusing it.
pub(crate) async fn log_in(opts: &Opts) -> Result<Conn, Error> {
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
