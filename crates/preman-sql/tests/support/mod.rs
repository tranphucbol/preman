//! What the SQLite tests and the live checks share.

#![allow(dead_code)]

use std::path::PathBuf;

use preman_errors::PremanError;
use preman_sql::{
    Dialect, KeptPolicy, Query, ResolvedUrl, Settings, SqlResult, WriteMode, bind::bind,
};
use preman_tls::certs::TlsCertOptions;

/// What the tests' queries say about a statement the server keeps at once.
pub const ADVICE: &str = "commit it";

/// The query `sql` against `url`, its tokens resolved from `vars`.
pub fn query(url: &str, sql: &str, vars: &[(&str, &str)], write: WriteMode) -> Query {
    let dialect = Dialect::of_url(url).expect("a supported url");
    let mut resolve = |token: &str| {
        let name = token.trim_start_matches("{{").trim_end_matches("}}").trim();
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
            .ok_or_else(|| PremanError::new(format!("undefined {name}")))
    };
    Query {
        url: ResolvedUrl::literal(url),
        base_dir: PathBuf::from("/"),
        bound: bind(sql, dialect, &mut resolve).expect("the query binds"),
        settings: Settings::default(),
        write,
        tls: TlsCertOptions::default(),
        kept: KeptPolicy::Refuse(ADVICE.to_owned()),
    }
}

pub async fn run(query: Query) -> Result<SqlResult, PremanError> {
    preman_sql::run(query, Box::pin(std::future::pending())).await
}

pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
}
