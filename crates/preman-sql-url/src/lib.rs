//! A connection url and the fields the connection tab shows are one value (record 134): editing a
//! field rewrites the url, editing the url refills the fields. [`parse`] splits a url as written
//! and [`UrlParts::compose`] puts it back byte for byte, so a field edit changes only its own span
//! of the url. A `{{token}}` is never split or escaped: it stands for whatever the active
//! environment gives it, which may hold any character.

const OPEN: &str = "{{";
const CLOSE: &str = "}}";
const AUTHORITY: &str = "//";
const SERVER_START: &str = "://";
/// The schemes of a schema registry, which is no database: its port is left as written.
const REGISTRY_SCHEMES: [&str; 2] = ["http", "https"];
const SCHEME_END: char = ':';
const QUERY_START: char = '?';
const PARAM_SEPARATOR: char = '&';
const PARAM_ASSIGN: char = '=';
const PATH_START: char = '/';
const USER_END: char = '@';
const PASSWORD_START: char = ':';
const PORT_START: char = ':';
const IPV6_OPEN: char = '[';
const IPV6_CLOSE: char = ']';
/// What a password is replaced with wherever a url is shown or recorded.
pub const MASKED_PASSWORD: &str = "•••••";
/// In the name of every parameter a driver reads a password from (`password`, `sslpassword`), but
/// for the short ones.
const PASSWORD_PARAM: &str = "password";
const PASSWORD_PARAM_SHORTS: [&str; 4] = ["pwd", "passwd", "pass", "auth"];
/// SQL Server's urls part their properties so, with no `?` before the first.
const PROPERTY_SEPARATOR: char = ';';
const FRAGMENT_START: char = '#';
/// Parts the servers of a url that names several, as Postgres reads one.
const SERVER_SEPARATOR: char = ',';
/// What to do about a password that breaks its url.
pub const UNESCAPED_PASSWORD: &str =
    "write @ / ? # and & in a user name or password as %40 %2F %3F %23 and %26";
/// The MySQL family's TLS parameter, as MySQL's own clients spell it.
const MYSQL_TLS_PARAM: &str = "ssl-mode";
/// The spelling `preman-sql` also accepts for the MySQL family, as libpq's.
const MYSQL_TLS_PARAM_ALIAS: &str = "sslmode";
const POSTGRES_TLS_PARAM: &str = "sslmode";
/// Postgres only: the schema unqualified names resolve against when a request names none.
pub const SCHEMA_PARAM: &str = "schema";
/// Characters a field value cannot hold as written: each would end its span of the url.
const ESCAPED: [(char, &str); 9] = [
    ('%', "%25"),
    ('@', "%40"),
    (':', "%3A"),
    ('/', "%2F"),
    ('?', "%3F"),
    ('#', "%23"),
    ('&', "%26"),
    ('=', "%3D"),
    (' ', "%20"),
];

/// A database a connection may name, from its url's scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Database {
    Mysql,
    Mariadb,
    Tidb,
    Postgres,
    Sqlite,
}

impl Database {
    /// What the database chip offers, in its order. MariaDB is read and kept, not offered.
    pub const CHOICES: [Database; 4] = [
        Database::Mysql,
        Database::Tidb,
        Database::Postgres,
        Database::Sqlite,
    ];

    /// The database a scheme names, case aside.
    pub fn of_scheme(scheme: &str) -> Option<Self> {
        match scheme.trim().to_ascii_lowercase().as_str() {
            "mysql" => Some(Self::Mysql),
            "mariadb" => Some(Self::Mariadb),
            "tidb" => Some(Self::Tidb),
            "postgres" | "postgresql" => Some(Self::Postgres),
            "sqlite" => Some(Self::Sqlite),
            _ => None,
        }
    }

    /// The database a url names, by its scheme.
    pub fn of_url(url: &str) -> Option<Self> {
        let (scheme, _) = url.split_once(SCHEME_END)?;
        if scheme.contains(OPEN) {
            return None;
        }
        Self::of_scheme(scheme)
    }

    /// The scheme picking it writes.
    pub fn scheme(self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
            Self::Tidb => "tidb",
            Self::Postgres => "postgres",
            Self::Sqlite => "sqlite",
        }
    }

    /// The product's name, as the chip and the picker show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Tidb => "TiDB",
            Self::Postgres => "Postgres",
            Self::Sqlite => "SQLite",
        }
    }

    /// The lower-case name the wire carries.
    pub fn slug(self) -> &'static str {
        self.scheme()
    }

    /// The port picking it sets; SQLite is a file and has none.
    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Mysql | Self::Mariadb => Some(3306),
            Self::Tidb => Some(4000),
            Self::Postgres => Some(5432),
            Self::Sqlite => None,
        }
    }

    /// SQLite names a file where the others name a server.
    pub fn is_file(self) -> bool {
        self == Self::Sqlite
    }

    fn is_mysql_family(self) -> bool {
        matches!(self, Self::Mysql | Self::Mariadb | Self::Tidb)
    }

    /// Whether the url's `{{token}}`-free form reaches the Postgres family.
    pub fn is_postgres(self) -> bool {
        self == Self::Postgres
    }
}

/// What the TLS select shows and writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tls {
    /// No TLS: `ssl-mode` absent or `DISABLED`, `sslmode=disable`.
    Off,
    /// TLS, any certificate: `ssl-mode=REQUIRED`, `sslmode=require`.
    Encrypt,
    /// TLS, the certificate checked against the host: `ssl-mode=VERIFY_IDENTITY`,
    /// `sslmode=verify-full`.
    VerifyIdentity,
    /// Anything else, kept as written: `VERIFY_CA`, `prefer`. Empty for a Postgres url without
    /// `sslmode`, which uses TLS when the server offers it.
    Written(String),
}

/// One `key=value` of the query, as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub key: String,
    pub value: String,
    /// `key=` rather than a bare `key`.
    assign: bool,
}

/// A url split into the spans the fields edit. Values are shown decoded; the flags remember the
/// separators an empty value still had, so [`UrlParts::compose`] writes back what was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlParts {
    /// The scheme as written: `postgresql` stays `postgresql`.
    pub scheme: String,
    pub database: Option<Database>,
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: String,
    /// The database name, the path after the host.
    pub name: String,
    /// SQLite: the path after `sqlite:`, relative to the workspace root unless absolute.
    pub file: String,
    pub params: Vec<Param>,
    authority: bool,
    at: bool,
    password_colon: bool,
    port_colon: bool,
    slash: bool,
    query: bool,
}

impl UrlParts {
    /// An empty url for `database`, its default port set.
    pub fn for_database(database: Database) -> Self {
        let mut parts = Self {
            scheme: database.scheme().to_owned(),
            database: Some(database),
            user: String::new(),
            password: String::new(),
            host: String::new(),
            port: String::new(),
            name: String::new(),
            file: String::new(),
            params: Vec::new(),
            authority: !database.is_file(),
            at: false,
            password_colon: false,
            port_colon: false,
            slash: false,
            query: false,
        };
        if let Some(port) = database.default_port() {
            parts.port = port.to_string();
        }
        parts
    }

    /// The url, as [`parse`] read it with the edits made since.
    pub fn compose(&self) -> String {
        let mut url = format!("{}{SCHEME_END}", self.scheme);
        if self.database.is_some_and(Database::is_file) || !self.authority {
            if self.authority {
                url.push_str(AUTHORITY);
            }
            url.push_str(&self.file);
        } else {
            url.push_str(AUTHORITY);
            let has_password = !self.password.is_empty() || self.password_colon;
            if !self.user.is_empty() || has_password || self.at {
                url.push_str(&escape(&self.user));
                if has_password {
                    url.push(PASSWORD_START);
                    url.push_str(&escape(&self.password));
                }
                url.push(USER_END);
            }
            url.push_str(&self.host);
            if !self.port.is_empty() || self.port_colon {
                url.push(PORT_START);
                url.push_str(&self.port);
            }
            if !self.name.is_empty() || self.slash {
                url.push(PATH_START);
                url.push_str(&escape(&self.name));
            }
        }
        if !self.params.is_empty() || self.query {
            url.push(QUERY_START);
            let params: Vec<String> = self
                .params
                .iter()
                .map(|param| {
                    if param.assign || !param.value.is_empty() {
                        format!("{}{PARAM_ASSIGN}{}", param.key, escape(&param.value))
                    } else {
                        param.key.clone()
                    }
                })
                .collect();
            url.push_str(&params.join(&PARAM_SEPARATOR.to_string()));
        }
        url
    }

    /// Drops the query, its `?` included.
    pub fn clear_params(&mut self) {
        self.params.clear();
        self.query = false;
    }

    /// The value of the first `key` parameter.
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|param| param.key == key)
            .map(|param| param.value.as_str())
    }

    /// Sets `key` where it stands, or appends it; `None` takes it out.
    pub fn set_param(&mut self, key: &str, value: Option<&str>) {
        match value {
            Some(value) => match self.params.iter_mut().find(|param| param.key == key) {
                Some(param) => {
                    param.value = value.to_owned();
                    param.assign = true;
                }
                None => self.params.push(Param {
                    key: key.to_owned(),
                    value: value.to_owned(),
                    assign: true,
                }),
            },
            None => self.params.retain(|param| param.key != key),
        }
        if self.params.is_empty() {
            self.query = false;
        }
    }

    /// The TLS parameter this url's database reads, as written when it is there.
    fn tls_key(&self) -> Option<&'static str> {
        let database = self.database?;
        if database.is_mysql_family() {
            Some(
                if self.param(MYSQL_TLS_PARAM).is_none()
                    && self.param(MYSQL_TLS_PARAM_ALIAS).is_some()
                {
                    MYSQL_TLS_PARAM_ALIAS
                } else {
                    MYSQL_TLS_PARAM
                },
            )
        } else if database.is_postgres() {
            Some(POSTGRES_TLS_PARAM)
        } else {
            None
        }
    }

    /// What the TLS select shows.
    pub fn tls(&self) -> Tls {
        let Some(key) = self.tls_key() else {
            return Tls::Off;
        };
        let written = self.param(key);
        if self.database.is_some_and(Database::is_postgres) {
            return match written {
                None => Tls::Written(String::new()),
                Some("disable") => Tls::Off,
                Some("require") => Tls::Encrypt,
                Some("verify-full") => Tls::VerifyIdentity,
                Some(other) => Tls::Written(other.to_owned()),
            };
        }
        match written.map(|value| value.to_ascii_uppercase().replace('-', "_")) {
            None => Tls::Off,
            Some(value) => match value.as_str() {
                "DISABLED" => Tls::Off,
                "REQUIRED" => Tls::Encrypt,
                "VERIFY_IDENTITY" => Tls::VerifyIdentity,
                _ => Tls::Written(written.unwrap_or_default().to_owned()),
            },
        }
    }

    /// Writes `tls` into the parameter the database reads. Off takes `ssl-mode` out of a MySQL
    /// url, where absent means off, and writes `sslmode=disable` into a Postgres one, where absent
    /// means TLS when offered.
    pub fn set_tls(&mut self, tls: &Tls) {
        let Some(key) = self.tls_key() else {
            return;
        };
        let postgres = self.database.is_some_and(Database::is_postgres);
        let value = match (tls, postgres) {
            (Tls::Off, false) => None,
            (Tls::Off, true) => Some("disable".to_owned()),
            (Tls::Encrypt, false) => Some("REQUIRED".to_owned()),
            (Tls::Encrypt, true) => Some("require".to_owned()),
            (Tls::VerifyIdentity, false) => Some("VERIFY_IDENTITY".to_owned()),
            (Tls::VerifyIdentity, true) => Some("verify-full".to_owned()),
            (Tls::Written(value), _) => Some(value.clone()).filter(|value| !value.is_empty()),
        };
        self.set_param(key, value.as_deref());
    }

    /// Switches the url to `database`: the scheme is rewritten, a port that was empty or the old
    /// database's default becomes the new default, and the TLS choice moves to the new database's
    /// parameter. SQLite keeps only the file; leaving it starts an empty server url.
    pub fn set_database(&mut self, database: Database) {
        if self.database == Some(database) {
            return;
        }
        if database.is_file() != self.database.is_some_and(Database::is_file) {
            let params = std::mem::take(&mut self.params);
            *self = Self::for_database(database);
            if !database.is_file() {
                self.params = params
                    .into_iter()
                    .filter(|param| param.key != SCHEMA_PARAM)
                    .collect();
                self.query = !self.params.is_empty();
            }
            return;
        }
        let tls = self.tls();
        let old_default = self
            .database
            .and_then(Database::default_port)
            .map(|port| port.to_string());
        if let Some(key) = self.tls_key() {
            self.set_param(key, None);
        }
        self.scheme = database.scheme().to_owned();
        self.database = Some(database);
        self.authority = true;
        if self.port.is_empty() || Some(&self.port) == old_default.as_ref() {
            self.port = database
                .default_port()
                .map(|port| port.to_string())
                .unwrap_or_default();
        }
        if !database.is_postgres() {
            self.set_param(SCHEMA_PARAM, None);
        }
        let carried = match tls {
            Tls::Written(_) => Tls::Off,
            other => other,
        };
        self.set_tls(&carried);
    }
}

/// Splits `url`. `None` when it has no scheme `preman` can split around: no `scheme:`, a scheme
/// inside a `{{token}}`, or a url that is one `{{token}}` as a whole.
pub fn parse(url: &str) -> Option<UrlParts> {
    let scheme_end = find_outside(url, &[SCHEME_END], false)?;
    let scheme = &url[..scheme_end];
    if scheme.is_empty() || scheme.contains(OPEN) || scheme.contains(CLOSE) {
        return None;
    }
    let database = Database::of_scheme(scheme);
    let rest = &url[scheme_end + 1..];
    let (body, query) = match find_outside(rest, &[QUERY_START], false) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let mut parts = UrlParts {
        scheme: scheme.to_owned(),
        database,
        user: String::new(),
        password: String::new(),
        host: String::new(),
        port: String::new(),
        name: String::new(),
        file: String::new(),
        params: query.map(parse_params).unwrap_or_default(),
        authority: false,
        at: false,
        password_colon: false,
        port_colon: false,
        slash: false,
        query: query.is_some(),
    };
    let authority = body.strip_prefix(AUTHORITY);
    parts.authority = authority.is_some();
    if database.is_some_and(Database::is_file) {
        parts.file = authority.unwrap_or(body).to_owned();
        return Some(parts);
    }
    let Some(authority) = authority else {
        // `mysql:something`: nothing to split, kept whole as the file span.
        parts.file = body.to_owned();
        return Some(parts);
    };
    let (authority, path) = match find_outside(authority, &[PATH_START], false) {
        Some(at) => (&authority[..at], Some(&authority[at + 1..])),
        None => (authority, None),
    };
    if let Some(path) = path {
        parts.slash = true;
        parts.name = unescape(path);
    }
    let host_port = match find_outside(authority, &[USER_END], true) {
        Some(at) => {
            parts.at = true;
            let user_info = &authority[..at];
            match find_outside(user_info, &[PASSWORD_START], false) {
                Some(colon) => {
                    parts.user = unescape(&user_info[..colon]);
                    parts.password = unescape(&user_info[colon + 1..]);
                    parts.password_colon = true;
                }
                None => parts.user = unescape(user_info),
            }
            &authority[at + 1..]
        }
        None => authority,
    };
    // An IPv6 host is bracketed and full of colons: only one after `]` starts the port.
    let port_at = if host_port.starts_with(IPV6_OPEN) {
        host_port
            .find(IPV6_CLOSE)
            .map(|close| close + 1)
            .filter(|after| host_port[*after..].starts_with(PORT_START))
    } else {
        find_outside(host_port, &[PORT_START], true)
    };
    match port_at {
        Some(at) => {
            parts.host = host_port[..at].to_owned();
            parts.port = host_port[at + 1..].to_owned();
            parts.port_colon = true;
        }
        _ => parts.host = host_port.to_owned(),
    }
    Some(parts)
}

fn parse_params(query: &str) -> Vec<Param> {
    if query.is_empty() {
        return Vec::new();
    }
    split_outside(query, PARAM_SEPARATOR)
        .into_iter()
        .map(|pair| match find_outside(pair, &[PARAM_ASSIGN], false) {
            Some(at) => Param {
                key: pair[..at].to_owned(),
                value: unescape(&pair[at + 1..]),
                assign: true,
            },
            None => Param {
                key: pair.to_owned(),
                value: String::new(),
                assign: false,
            },
        })
        .collect()
}

/// The name inside `value` when `value` is one `{{token}}` and nothing else.
pub fn token_name(value: &str) -> Option<&str> {
    let inner = value.trim().strip_prefix(OPEN)?.strip_suffix(CLOSE)?;
    (!inner.contains(OPEN) && !inner.contains(CLOSE)).then(|| inner.trim())
}

/// The names of every `{{token}}` in `text`, in order, each once.
pub fn token_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find(OPEN) {
        let after = &rest[open + OPEN.len()..];
        let Some(close) = after.find(CLOSE) else {
            break;
        };
        let name = after[..close].trim();
        if !name.is_empty() && !name.contains(OPEN) && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
        rest = &after[close + CLOSE.len()..];
    }
    names
}

/// A stretch of a url a password may stand in.
#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
    /// In the login rather than in a parameter.
    login: bool,
}

/// Where `url` may hold a password. A password with a `/`, `?` or `@` written as it is makes the
/// url ambiguous, so the login is read as wide as it can be: from the first `:` past the `//` to
/// the last `@`. That may take in more than the password and never less; so may a parameter after a
/// `;`, whose value can hold any separator, and a fragment, which says nothing of what it holds.
///
/// `mysql://app:hunter2`, its host forgotten, has a password where the port stands. A port that is
/// no number is taken for one, to the end of the url, since a password may hold a `/`.
fn password_spans(url: &str) -> Vec<Span> {
    let mut spans = spans_past_the_port(url);
    if let Some(port) = port_span(url).filter(|port| !are_ports(&url[port.start..port.end])) {
        spans.retain(|span| span.end <= port.start);
        spans.push(Span {
            end: url.len(),
            ..port
        });
    }
    spans
}

/// [`password_spans`] of a url whose port can only be a port.
fn spans_past_the_port(url: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let is_file = Database::of_url(url).is_some_and(Database::is_file);
    if !is_file
        && let Some(end) = find_outside(url, &[USER_END], true)
        && let Some(start) = login_password_start(url).filter(|start| *start < end)
    {
        spans.push(Span {
            start,
            end,
            login: true,
        });
    }
    let login_end = spans.first().map_or(0, |login| login.end);
    if !is_file && let Some(at) = find_outside(&url[login_end..], &[FRAGMENT_START], false) {
        spans.push(Span {
            start: login_end + at + 1,
            end: url.len(),
            login: false,
        });
    }
    let starts: &[char] = if is_file {
        &[QUERY_START, PARAM_SEPARATOR]
    } else {
        &[QUERY_START, PARAM_SEPARATOR, PROPERTY_SEPARATOR]
    };
    let mut from = 0;
    while let Some(at) = find_outside(&url[from..], starts, false) {
        let to_the_end = url[from + at..].starts_with(PROPERTY_SEPARATOR);
        from += at + 1;
        let mut pair = &url[from..];
        if !to_the_end && let Some(end) = find_outside(pair, &[PARAM_SEPARATOR], false) {
            pair = &pair[..end];
        }
        if let Some(assign) = find_outside(pair, &[PARAM_ASSIGN], false)
            && is_password_param(&pair[..assign])
        {
            spans.push(Span {
                start: from + assign + 1,
                end: from + pair.len(),
                login: false,
            });
        }
    }
    spans.sort_by_key(|span| span.start);
    let mut apart: Vec<Span> = Vec::new();
    for span in spans {
        match apart.last_mut() {
            Some(last) if span.start <= last.end => {
                last.end = last.end.max(span.end);
                last.login |= span.login;
            }
            _ => apart.push(span),
        }
    }
    apart
}

/// Where the port stands in a url without a login, to the end of its server.
fn port_span(url: &str) -> Option<Span> {
    if Database::of_url(url).is_some_and(Database::is_file)
        || find_outside(url, &[USER_END], false).is_some()
    {
        return None;
    }
    let start = match url.find(SERVER_START) {
        Some(at) if REGISTRY_SCHEMES.contains(&&url[..at]) => return None,
        Some(at) => at + SERVER_START.len(),
        None => 0,
    };
    let ends = [PATH_START, QUERY_START, FRAGMENT_START, PROPERTY_SEPARATOR];
    let end = find_outside(&url[start..], &ends, false).map_or(url.len(), |at| start + at);
    Some(Span {
        start: start + port_start(&url[start..end])?,
        end,
        login: true,
    })
}

/// Where the port starts in `host:port`. The colons inside an IPv6 address are its own.
fn port_start(host_port: &str) -> Option<usize> {
    if host_port.parse::<std::net::Ipv6Addr>().is_ok() {
        return None;
    }
    let host = host_port
        .starts_with(IPV6_OPEN)
        .then(|| host_port.find(IPV6_CLOSE))
        .flatten()
        .unwrap_or(0);
    find_outside(&host_port[host..], &[PORT_START], false).map(|at| host + at + 1)
}

/// Whether a [`port_span`] holds a port, and `host:port` for every further server.
fn are_ports(text: &str) -> bool {
    let mut servers = split_outside(text, SERVER_SEPARATOR).into_iter();
    servers.next().is_none_or(is_port)
        && servers.all(|server| port_start(server).is_some_and(|at| is_port(&server[at..])))
}

/// Where the login's password would start: `None` when the url has no `:` for one. Without a `//`
/// nothing says what stands before the `@`, so all of it counts.
fn login_password_start(url: &str) -> Option<usize> {
    let Some(colon) = find_outside(url, &[SCHEME_END], false) else {
        return Some(0);
    };
    let after = colon + 1;
    if !url[after..].starts_with(AUTHORITY) {
        return Some(after);
    }
    let login = after + AUTHORITY.len();
    find_outside(&url[login..], &[PASSWORD_START], false).map(|at| login + at + 1)
}

fn is_password_param(key: &str) -> bool {
    let key = percent_decoded(key).trim().to_ascii_lowercase();
    key.contains(PASSWORD_PARAM) || PASSWORD_PARAM_SHORTS.contains(&key.as_str())
}

/// `text` with every `%XX` read, as a driver reads a parameter's name.
fn percent_decoded(text: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let code = after
            .get(..2)
            .filter(|_| *first == b'%')
            .and_then(|code| std::str::from_utf8(code).ok())
            .and_then(|code| u8::from_str_radix(code, 16).ok());
        out.push(code.unwrap_or(*first));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The spans of `url` that show a password: not empty, and not one `{{token}}` alone unless
/// `login_tokens` counts a token in the login too.
fn shown_passwords(url: &str, login_tokens: bool) -> Vec<Span> {
    let mut spans = password_spans(url);
    retain_shown(url, &mut spans, login_tokens);
    spans
}

fn retain_shown(url: &str, spans: &mut Vec<Span>, login_tokens: bool) {
    spans.retain(|span| {
        let text = &url[span.start..span.end];
        !text.is_empty() && (token_name(text).is_none() || (login_tokens && span.login))
    });
}

fn replaced<'a>(url: &str, spans: &[Span], mut with: impl FnMut(usize) -> &'a str) -> String {
    let mut out = String::with_capacity(url.len());
    let mut from = 0;
    for (index, span) in spans.iter().enumerate() {
        out.push_str(&url[from..span.start]);
        out.push_str(with(index));
        from = span.end;
    }
    out.push_str(&url[from..]);
    out
}

/// `url` as it may be shown: every password in it, of the login and of the parameters, is
/// [`MASKED_PASSWORD`]. A `{{token}}` that is the whole password stays, as it shows none.
pub fn masked(url: &str) -> String {
    replaced(url, &shown_passwords(url, false), |_| MASKED_PASSWORD)
}

/// [`masked`] for a Kafka broker: it holds no login, so its port is never taken for a password.
pub fn masked_broker(broker: &str) -> String {
    let mut spans = spans_past_the_port(broker);
    retain_shown(broker, &mut spans, false);
    replaced(broker, &spans, |_| MASKED_PASSWORD)
}

/// [`masked`], with a `{{token}}` that is the login's password masked too: how a run and history
/// show a url.
pub fn masked_login(url: &str) -> String {
    replaced(url, &shown_passwords(url, true), |_| MASKED_PASSWORD)
}

/// How sure it is that a stretch of a url is a password, and whether it broke the url.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// It stands whole where a driver reads one.
    Whole,
    /// It holds a character that ends its place: a piece of it is a host, a port or a path to a
    /// driver.
    Broken,
    /// It may be one, or a database name or a parameter that holds an `@`.
    Doubtful,
}

/// The passwords `url` holds, read as a driver splits it: unlike [`password_spans`], which takes in
/// whatever may be a piece of one.
fn held_passwords(url: &str) -> Vec<(Span, Reading)> {
    let mut held: Vec<(Span, Reading)> = held_login(url).into_iter().collect();
    let mut from = held.first().map_or(0, |(login, _)| login.end);
    while let Some(at) = find_outside(&url[from..], &[QUERY_START, PARAM_SEPARATOR], false) {
        from += at + 1;
        let end = find_outside(&url[from..], &[PARAM_SEPARATOR], false)
            .map_or(url.len(), |end| from + end);
        if let Some(assign) = find_outside(&url[from..end], &[PARAM_ASSIGN], false)
            && is_password_param(&url[from..from + assign])
        {
            let span = Span {
                start: from + assign + 1,
                end,
                login: false,
            };
            held.push((span, Reading::Whole));
        }
    }
    held
}

fn held_login(url: &str) -> Option<(Span, Reading)> {
    if Database::of_url(url).is_some_and(Database::is_file) {
        return None;
    }
    let start = find_outside(url, &[SCHEME_END], false)? + 1;
    let start = start
        + url[start..]
            .starts_with(AUTHORITY)
            .then_some(AUTHORITY.len())?;
    let end = find_outside(
        &url[start..],
        &[PATH_START, QUERY_START, FRAGMENT_START],
        false,
    )
    .map_or(url.len(), |at| start + at);
    let authority = &url[start..end];
    let password = start + find_outside(authority, &[PASSWORD_START], false)? + 1;
    let user_end = find_outside(authority, &[USER_END], true).map(|at| start + at);
    if user_end.is_some_and(|at| at < password) {
        return None;
    }
    let span = |end| Span {
        start: password,
        end,
        login: true,
    };
    let whole = user_end.map(|at| (span(at), Reading::Whole));
    let settled = user_end.is_some_and(|at| {
        let text = &url[password..at];
        text == MASKED_PASSWORD || token_name(text).is_some()
    });
    let Some((stray, place)) = stray_user_end(&url[end..]).filter(|_| !settled) else {
        return whole;
    };
    let host_port = &url[user_end.map_or(start, |at| at + 1)..end];
    let reading = match place {
        // `a@b` is what this parameter holds; a login may well have ended before it.
        Place::Parameter if whole.is_some() => return whole,
        Place::Parameter => Reading::Doubtful,
        _ if !is_port(port_of(host_port)) => Reading::Broken,
        Place::Bare if whole.is_none() && !url[end..].starts_with(PATH_START) => Reading::Broken,
        _ => Reading::Doubtful,
    };
    Some((span(end + stray), reading))
}

enum Place {
    Path,
    /// A piece of the query or of the fragment that is no `key=value`.
    Bare,
    Parameter,
}

/// The `@` past the host and port that most likely ends a login which holds a `/`, `?` or `#`.
fn stray_user_end(rest: &str) -> Option<(usize, Place)> {
    let query = find_outside(rest, &[QUERY_START, FRAGMENT_START], false).unwrap_or(rest.len());
    if let Some(at) = find_outside(&rest[..query], &[USER_END], true) {
        return Some((at, Place::Path));
    }
    let mut from = query;
    let mut parameter = None;
    for piece in split_outside(&rest[query..], PARAM_SEPARATOR) {
        if let Some(at) = find_outside(piece, &[USER_END], true) {
            if find_outside(&piece[..at], &[PARAM_ASSIGN], false).is_none() {
                return Some((from + at, Place::Bare));
            }
            parameter = Some((from + at, Place::Parameter));
        }
        from += piece.len() + PARAM_SEPARATOR.len_utf8();
    }
    parameter
}

fn port_of(host_port: &str) -> &str {
    if host_port.ends_with(IPV6_CLOSE) {
        return "";
    }
    find_outside(host_port, &[PORT_START], true).map_or("", |at| &host_port[at + 1..])
}

/// Whether `port` is a number, or may be one once its `{{tokens}}` are filled in.
pub fn is_port(port: &str) -> bool {
    let number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let mut rest = port;
    while let Some(open) = rest.find(OPEN)
        && let Some(close) = rest[open..].find(CLOSE)
    {
        if !number(&rest[..open]) {
            return false;
        }
        rest = &rest[open + close + CLOSE.len()..];
    }
    number(rest)
}

/// The names of the `{{tokens}}` standing for the port of a url without a login. One whose value is
/// no number may be a password, its host forgotten.
pub fn port_tokens(url: &str) -> Vec<String> {
    port_span(url)
        .map(|port| token_names(&url[port.start..port.end]))
        .unwrap_or_default()
}

/// A connection's url with its variables filled in, once: what a driver connects to, and what may
/// be said about it. Which text is a password is read from the url as written, since a `/` or `&` in
/// a variable's value would make it part of the host or of another parameter.
#[derive(Clone)]
pub struct ResolvedUrl {
    url: String,
    shown: String,
    /// The pieces of a password a driver may have read as something else, longest first.
    loose: Vec<String>,
    broken: bool,
}

/// Never the passwords.
impl std::fmt::Debug for ResolvedUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.shown)
    }
}

impl ResolvedUrl {
    /// `written` with its variables filled in by `resolve`.
    pub fn read<E>(written: &str, resolve: impl Fn(&str) -> Result<String, E>) -> Result<Self, E> {
        // A failure names what the whole url misses, not one piece of it.
        let piece =
            |text: &str| resolve(text).map_err(|error| resolve(written).err().unwrap_or(error));
        let mut url = String::new();
        let mut safe = String::new();
        let mut suspects: Vec<(String, Reading)> = Vec::new();
        let mut from = 0;
        if let Some(port) = port_span(written) {
            let before = piece(&written[..port.start])?;
            let text = piece(&written[port.start..port.end])?;
            url.push_str(&before);
            url.push_str(&text);
            safe.push_str(&before);
            // With an `@` the value holds the host too, and is read with the whole url below.
            if are_ports(&text) || text.contains(USER_END) {
                safe.push_str(&text);
            } else {
                safe.push_str(MASKED_PASSWORD);
            }
            from = port.end;
        }
        for (span, reading) in held_passwords(written) {
            let before = piece(&written[from..span.start])?;
            let password = piece(&written[span.start..span.end])?;
            url.push_str(&before);
            url.push_str(&password);
            safe.push_str(&before);
            if !password.is_empty() {
                safe.push_str(MASKED_PASSWORD);
            }
            let ends_early: &[char] = if span.login {
                &[PATH_START, QUERY_START, FRAGMENT_START]
            } else {
                &[PARAM_SEPARATOR]
            };
            let reading = if reading == Reading::Whole && password.contains(ends_early) {
                Reading::Broken
            } else {
                reading
            };
            suspects.push((password, reading));
            from = span.end;
        }
        let rest = piece(&written[from..])?;
        url.push_str(&rest);
        safe.push_str(&rest);
        // A variable may hold a login, or the whole url.
        for (span, reading) in held_passwords(&safe) {
            suspects.push((safe[span.start..span.end].to_owned(), reading));
        }
        suspects.retain(|(_, reading)| *reading != Reading::Whole);
        let is_file = Database::of_url(&url).is_some_and(Database::is_file);
        Ok(Self {
            broken: !is_file
                && suspects
                    .iter()
                    .any(|(_, reading)| *reading == Reading::Broken),
            loose: loose_pieces(suspects.iter().map(|(password, _)| password.as_str())),
            shown: masked_login(&safe),
            url,
        })
    }

    /// A url with no variables in it.
    pub fn literal(url: &str) -> Self {
        match Self::read(url, |text| {
            Ok::<_, std::convert::Infallible>(text.to_owned())
        }) {
            Ok(url) => url,
            Err(never) => match never {},
        }
    }

    /// The url a driver connects to, its passwords in it.
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// The url as a message, a run or history may show it.
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// A driver's words on this url. They may quote what it took for a host or a parameter, so the
    /// pieces of a password that broke the url are masked in them; the rest is the cause.
    pub fn cause(&self, words: impl std::fmt::Display) -> String {
        self.loose
            .iter()
            .fold(words.to_string(), |words, piece| hide_word(&words, piece))
    }

    /// What to do about a password that broke the url; `None` when none did.
    pub fn advice(&self) -> Option<&'static str> {
        self.broken.then_some(UNESCAPED_PASSWORD)
    }
}

/// Every piece a driver may quote of `passwords`: split where a url is, and decoded.
fn loose_pieces<'a>(passwords: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut pieces: Vec<String> = Vec::new();
    for password in passwords {
        let split = password.split([
            PATH_START,
            QUERY_START,
            FRAGMENT_START,
            PARAM_SEPARATOR,
            PARAM_ASSIGN,
            PORT_START,
            USER_END,
        ]);
        for piece in std::iter::once(password).chain(split) {
            pieces.push(percent_decoded(piece));
            pieces.push(percent_decoded(&piece.replace('+', " ")));
            pieces.push(piece.to_owned());
        }
    }
    pieces.retain(|piece| !piece.trim().is_empty() && piece != MASKED_PASSWORD);
    pieces.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    pieces.dedup();
    pieces
}

/// `text` with `word` masked wherever it is not a piece of a longer one.
fn hide_word(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (at, _) in text.match_indices(word) {
        let end = at + word.len();
        let within = text[..at].ends_with(char::is_alphanumeric)
            && word.starts_with(char::is_alphanumeric)
            || text[end..].starts_with(char::is_alphanumeric)
                && word.ends_with(char::is_alphanumeric);
        if !within {
            out.push_str(&text[from..at]);
            out.push_str(MASKED_PASSWORD);
            from = end;
        }
    }
    out.push_str(&text[from..]);
    out
}

/// What a field showing `masked(current)` committed, the passwords behind the masks put back. A mask
/// stands for the password of the same place, so another one may be deleted beside it. Left as typed
/// when a mask can no longer be told to stand for one of them.
pub fn unmasked(typed: &str, current: &str) -> String {
    let mut masks = shown_passwords(typed, false);
    for span in &mut masks {
        // The mask of a password whose host was forgotten, with the rest of the url typed after it.
        if span.login
            && span.end == typed.len()
            && let Some(after) = typed[span.start..].strip_prefix(MASKED_PASSWORD)
            && after.starts_with([PATH_START, QUERY_START, FRAGMENT_START])
        {
            span.end = span.start + MASKED_PASSWORD.len();
        }
    }
    masks.retain(|span| &typed[span.start..span.end] == MASKED_PASSWORD);
    let written = shown_passwords(current, false);
    let mut passwords = Vec::with_capacity(masks.len());
    for (index, mask) in masks.iter().enumerate() {
        let place = place_of(typed, mask);
        let same = |url: &str, spans: &[Span]| -> Vec<Span> {
            let mut spans = spans.to_vec();
            spans.retain(|span| place_of(url, span) == place);
            spans
        };
        let behind = same(current, &written);
        if behind.len() != same(typed, &masks).len() {
            return typed.to_owned();
        }
        let nth = same(typed, &masks[..index]).len();
        passwords.push(&current[behind[nth].start..behind[nth].end]);
    }
    replaced(typed, &masks, |index| passwords[index])
}

/// What a password's place in `url` is called: nothing for the login's, `#` for the fragment, the
/// parameter's `key=` for the others.
fn place_of<'a>(url: &'a str, span: &Span) -> &'a str {
    if span.login {
        return "";
    }
    let before = &url[..span.start];
    if before.ends_with(FRAGMENT_START) {
        return &before[before.len() - FRAGMENT_START.len_utf8()..];
    }
    let key = find_outside(
        before,
        &[QUERY_START, PARAM_SEPARATOR, PROPERTY_SEPARATOR],
        true,
    );
    &before[key.map_or(0, |at| at + 1)..]
}

/// The names of the `{{tokens}}` standing where a password may.
pub fn password_tokens(url: &str) -> Vec<String> {
    password_spans(url)
        .iter()
        .flat_map(|span| token_names(&url[span.start..span.end]))
        .collect()
}

/// [`parse`] for a caller that shows the fields: `None` when a password written as it is would end
/// up in one of them, `app:s/3@host` reading as host `app` and port `s`.
pub fn shown_parts(url: &str) -> Option<UrlParts> {
    let parts = parse(url)?;
    let masked = parse(&masked(url))?;
    (parts.host == masked.host
        && parts.port == masked.port
        && parts.name == masked.name
        && parts.file == masked.file)
        .then_some(parts)
}

/// The variable name a password moved out of `connection`'s url gets: the connection's name in
/// camelCase, its trailing `db` word dropped, then `Pw` (`orders_db` gives `ordersPw`).
pub fn password_variable(connection: &str) -> String {
    let mut words: Vec<String> = connection
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if words.len() > 1 && words.last().is_some_and(|word| word == "db") {
        words.pop();
    }
    let mut name = String::new();
    for (index, word) in words.iter().enumerate() {
        if index == 0 {
            name.push_str(word);
        } else {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                name.push(first.to_ascii_uppercase());
                name.push_str(chars.as_str());
            }
        }
    }
    if name.is_empty() {
        name.push_str("connection");
    }
    name.push_str("Pw");
    name
}

/// Where the first (or, with `last`, the final) of `targets` stands outside any `{{token}}`. A
/// `{{` that nothing closes is text.
fn find_outside(text: &str, targets: &[char], last: bool) -> Option<usize> {
    let mut found = None;
    let mut index = 0;
    while let Some(c) = text[index..].chars().next() {
        if let Some(after) = text[index..].strip_prefix(OPEN)
            && let Some(close) = after.find(CLOSE)
        {
            index += OPEN.len() + close + CLOSE.len();
            continue;
        }
        if targets.contains(&c) {
            found = Some(index);
            if !last {
                return found;
            }
        }
        index += c.len_utf8();
    }
    found
}

fn split_outside(text: &str, separator: char) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(at) = find_outside(rest, &[separator], false) {
        pieces.push(&rest[..at]);
        rest = &rest[at + separator.len_utf8()..];
    }
    pieces.push(rest);
    pieces
}

/// `value` with the characters that would end its span percent-encoded, `{{tokens}}` left whole:
/// what a field's value is as written in a url, and so what a `{{variable}}` standing for it holds.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix(OPEN)
            && let Some(close) = after.find(CLOSE)
        {
            let end = OPEN.len() + close + CLOSE.len();
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        match ESCAPED.iter().find(|(raw, _)| *raw == c) {
            Some((_, code)) => out.push_str(code),
            None => out.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The reverse of [`escape`]; any other `%XX` is kept as written.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while !rest.is_empty() {
        if rest.starts_with('%')
            && let Some((raw, code)) = ESCAPED
                .iter()
                .find(|(_, code)| rest.get(..3).is_some_and(|head| head == *code))
        {
            out.push(*raw);
            rest = &rest[code.len()..];
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(url: &str) {
        let parts = parse(url).unwrap_or_else(|| panic!("{url} splits"));
        assert_eq!(parts.compose(), url, "{parts:?}");
    }

    #[test]
    fn given_urls_as_written_when_split_and_composed_then_every_byte_comes_back() {
        for url in [
            "mysql://app:{{ordersPw}}@orders-qc.db.internal:3306/orders?ssl-mode=VERIFY_IDENTITY",
            "mysql://root:preman@127.0.0.1:13306/shop",
            "tidb://root@127.0.0.1:14000/shop",
            "postgresql://postgres:preman@127.0.0.1:15432/shop?sslmode=disable&schema=public",
            "postgres://h/db",
            "mysql://root:@h:/",
            "mysql://h?",
            "mysql://[::1]:3306/db",
            "mysql://{{user}}:{{pw}}@{{host}}:{{port}}/{{db}}?ssl-mode={{tls}}",
            "sqlite:shop.db",
            "sqlite://./data/a b.db",
            "sqlite:/abs/path.db?mode=ro",
            "mysql://a%40b:p%3Aw@h/db",
        ] {
            round_trip(url);
        }
    }

    #[test]
    fn given_a_url_when_split_then_each_field_holds_its_span() {
        let parts = parse(
            "mysql://app:{{ordersPw}}@orders-qc.db.internal:3306/orders?ssl-mode=VERIFY_IDENTITY",
        )
        .unwrap();
        assert_eq!(parts.database, Some(Database::Mysql));
        assert_eq!(parts.user, "app");
        assert_eq!(parts.password, "{{ordersPw}}");
        assert_eq!(parts.host, "orders-qc.db.internal");
        assert_eq!(parts.port, "3306");
        assert_eq!(parts.name, "orders");
        assert_eq!(parts.tls(), Tls::VerifyIdentity);
    }

    #[test]
    fn given_a_token_holding_separators_when_split_then_it_stays_one_value() {
        let parts = parse("postgres://{{a:b}}@{{h/x}}:5432/db").unwrap();
        assert_eq!(parts.user, "{{a:b}}");
        assert_eq!(parts.host, "{{h/x}}");
        assert_eq!(parts.name, "db");
    }

    #[test]
    fn given_a_url_that_is_one_token_when_split_then_nothing_is_split() {
        assert_eq!(parse("{{mysqlUrl}}"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("{{scheme}}://h/db"), None);
    }

    #[test]
    fn given_a_password_with_separators_when_typed_then_the_url_escapes_it() {
        let mut parts = parse("mysql://app@h:3306/db").unwrap();
        parts.password = "p@ss:w/rd".into();
        assert_eq!(parts.compose(), "mysql://app:p%40ss%3Aw%2Frd@h:3306/db");
        assert_eq!(parse(&parts.compose()).unwrap().password, "p@ss:w/rd");
    }

    #[test]
    fn given_a_field_edit_when_composed_then_only_its_span_changes() {
        let mut parts =
            parse("mysql://app:pw@h:3306/orders?ssl-mode=REQUIRED&charset=utf8").unwrap();
        parts.host = "orders-qc.db.internal".into();
        assert_eq!(
            parts.compose(),
            "mysql://app:pw@orders-qc.db.internal:3306/orders?ssl-mode=REQUIRED&charset=utf8"
        );
    }

    #[test]
    fn given_each_tls_choice_when_set_then_the_dialects_parameter_is_written() {
        let mut mysql = parse("mysql://h:3306/db?charset=utf8").unwrap();
        mysql.set_tls(&Tls::VerifyIdentity);
        assert_eq!(
            mysql.compose(),
            "mysql://h:3306/db?charset=utf8&ssl-mode=VERIFY_IDENTITY"
        );
        mysql.set_tls(&Tls::Encrypt);
        assert_eq!(
            mysql.compose(),
            "mysql://h:3306/db?charset=utf8&ssl-mode=REQUIRED"
        );
        mysql.set_tls(&Tls::Off);
        assert_eq!(mysql.compose(), "mysql://h:3306/db?charset=utf8");

        let mut postgres = parse("postgres://h:5432/db").unwrap();
        assert_eq!(postgres.tls(), Tls::Written(String::new()));
        postgres.set_tls(&Tls::Off);
        assert_eq!(postgres.compose(), "postgres://h:5432/db?sslmode=disable");
        postgres.set_tls(&Tls::VerifyIdentity);
        assert_eq!(
            postgres.compose(),
            "postgres://h:5432/db?sslmode=verify-full"
        );
    }

    #[test]
    fn given_a_mysql_url_spelling_sslmode_when_tls_is_set_then_that_spelling_is_kept() {
        let mut parts = parse("mysql://h/db?sslmode=REQUIRED").unwrap();
        assert_eq!(parts.tls(), Tls::Encrypt);
        parts.set_tls(&Tls::VerifyIdentity);
        assert_eq!(parts.compose(), "mysql://h/db?sslmode=VERIFY_IDENTITY");
    }

    #[test]
    fn given_an_unlisted_tls_mode_when_read_then_it_is_kept_as_written() {
        let parts = parse("mysql://h/db?ssl-mode=VERIFY_CA").unwrap();
        assert_eq!(parts.tls(), Tls::Written("VERIFY_CA".into()));
    }

    #[test]
    fn given_a_database_pick_when_the_port_was_the_old_default_then_the_new_default_replaces_it() {
        let mut parts = parse("mysql://root@h:3306/shop?ssl-mode=REQUIRED").unwrap();
        parts.set_database(Database::Postgres);
        assert_eq!(
            parts.compose(),
            "postgres://root@h:5432/shop?sslmode=require"
        );
        parts.set_database(Database::Tidb);
        assert_eq!(parts.compose(), "tidb://root@h:4000/shop?ssl-mode=REQUIRED");
    }

    #[test]
    fn given_a_database_pick_when_the_port_was_chosen_then_it_stays() {
        let mut parts = parse("mysql://root@h:13306/shop").unwrap();
        parts.set_database(Database::Tidb);
        assert_eq!(parts.compose(), "tidb://root@h:13306/shop");
    }

    #[test]
    fn given_sqlite_picked_when_composed_then_only_a_file_remains() {
        let mut parts = parse("mysql://root@h:3306/shop").unwrap();
        parts.set_database(Database::Sqlite);
        assert_eq!(parts.compose(), "sqlite:");
        parts.file = "shop.db".into();
        assert_eq!(parts.compose(), "sqlite:shop.db");
        parts.set_database(Database::Mysql);
        assert_eq!(parts.compose(), "mysql://:3306");
    }

    #[test]
    fn given_a_new_connection_when_a_database_is_picked_then_its_default_port_is_set() {
        assert_eq!(
            UrlParts::for_database(Database::Tidb).compose(),
            "tidb://:4000"
        );
        assert_eq!(
            UrlParts::for_database(Database::Sqlite).compose(),
            "sqlite:"
        );
    }

    #[test]
    fn given_a_literal_password_when_masked_then_dots_replace_it_and_a_token_stays() {
        assert_eq!(masked("mysql://app:s3cr@t@h/db"), "mysql://app:•••••@h/db");
        assert_eq!(masked("mysql://app:{{pw}}@h/db"), "mysql://app:{{pw}}@h/db");
        assert_eq!(masked("mysql://app@h/db"), "mysql://app@h/db");
    }

    #[test]
    fn given_a_password_a_url_should_have_escaped_when_masked_then_none_of_it_shows() {
        for (url, shown) in [
            (
                "https://key:ab/cd@reg.example",
                "https://key:•••••@reg.example",
            ),
            (
                "mysql://app:s/3@db.example:3306/shop",
                "mysql://app:•••••@db.example:3306/shop",
            ),
            ("mysql://app:a?b#c&d@h/db", "mysql://app:•••••@h/db"),
            ("mysql://app:a{{b@h/db", "mysql://app:•••••@h/db"),
            ("mysql://app:s3{{pw}}@h/db", "mysql://app:•••••@h/db"),
            ("app:s3cret@db", "app:•••••@db"),
            ("mysql:app:pw@h", "mysql:•••••@h"),
            ("s3cret@db", "•••••@db"),
        ] {
            assert_eq!(masked(url), shown, "{url}");
            assert_eq!(masked_login(url), shown, "{url}");
            assert_eq!(masked(shown), shown, "masked twice");
        }
    }

    #[test]
    fn given_a_url_without_its_host_when_shown_then_a_port_that_is_no_number_is_masked() {
        for (url, shown) in [
            ("mysql://app:hunter2", "mysql://app:•••••"),
            ("mysql://app:hun/ter2?a=b#c", "mysql://app:•••••"),
            ("postgres://app:12hunter/db", "postgres://app:•••••"),
            ("tidb://app:hun]ter2", "tidb://app:•••••"),
            ("mysql://app:hun{{x}}", "mysql://app:•••••"),
            ("mysql://app:{{x}}hun", "mysql://app:•••••"),
            ("mysql://app:12:hun", "mysql://app:•••••"),
            ("mysql://app:12,hun", "mysql://app:•••••"),
            ("redis://app:hunter2", "redis://app:•••••"),
            ("mysql://[::1]:hunter2/db", "mysql://[::1]:•••••"),
            ("app:hunter2", "app:•••••"),
        ] {
            assert_eq!(masked(url), shown, "{url}");
            assert_eq!(masked_login(url), shown, "{url}");
            assert_eq!(masked(shown), shown, "masked twice");
            assert_eq!(ResolvedUrl::literal(url).shown(), shown, "{url}");
            assert_eq!(ResolvedUrl::literal(url).as_str(), url);
            assert_eq!(shown_parts(url), None, "{url}");
            assert_eq!(unmasked(shown, url), url, "committed as shown");
        }
    }

    #[test]
    fn given_a_port_that_may_be_a_number_when_shown_then_the_url_stays() {
        for url in [
            "mysql://h",
            "mysql://h:3306/db",
            "mysql://h:/db",
            "mysql://h:{{port}}/db",
            "mysql://h:33{{rest}}/db",
            "mysql://{{host}}:{{port}}/{{db}}",
            "mysql://[::1]/db",
            "mysql://[::1]:3306/db",
            "mysql://[::1]:{{port}}/db",
            "mysql://::1/db",
            "postgres://h1:5432,h2:5433/db",
            "postgres://h1,h2:5433/db",
            "jdbc:mysql://h:3306/db",
            "sqlserver://h:1433;user=sa",
            "localhost:3306",
            "sqlite:a:b.db",
            "https://registry:no/apis",
            "{{url}}",
        ] {
            assert_eq!(masked(url), url);
            assert_eq!(masked_login(url), url);
        }
    }

    #[test]
    fn given_a_port_held_in_a_variable_when_resolved_then_only_a_number_shows() {
        for (value, shown) in [
            ("3306", "mysql://app:3306/db"),
            ("hunter2", "mysql://app:•••••"),
            ("12/hunter2", "mysql://app:•••••"),
            ("hunter2@h", "mysql://app:•••••@h/db"),
            ("", "mysql://app:/db"),
        ] {
            let url = ResolvedUrl::read("mysql://app:{{port}}/db", |text| {
                Ok::<_, String>(text.replace("{{port}}", value))
            })
            .unwrap();
            assert_eq!(url.shown(), shown, "{value}");
            assert_eq!(url.as_str(), format!("mysql://app:{value}/db"));
        }
        assert_eq!(port_tokens("mysql://app:{{port}}/{{db}}"), ["port"]);
        assert!(port_tokens("mysql://app:{{pw}}@h/db").is_empty());
    }

    #[test]
    fn given_a_masked_url_without_its_host_when_the_host_is_typed_then_the_password_comes_back() {
        let current = "mysql://app:hun/ter2";
        for (typed, kept) in [
            ("mysql://app:•••••@h/db", "mysql://app:hun/ter2@h/db"),
            ("mysql://app2:•••••", "mysql://app2:hun/ter2"),
            ("mysql://app:•••••/db", "mysql://app:hun/ter2/db"),
            ("mysql://app:•••••?a=b", "mysql://app:hun/ter2?a=b"),
            ("mysql://h:3306/db", "mysql://h:3306/db"),
        ] {
            assert_eq!(unmasked(typed, current), kept, "{typed}");
        }
    }

    #[test]
    fn given_a_kafka_broker_when_masked_then_its_port_is_never_a_password() {
        for broker in ["h:9092", "h:abc", "kafka://h:abc", "h:{{port}}"] {
            assert_eq!(masked_broker(broker), broker);
        }
        assert_eq!(masked_broker("app:hunter2@h:9092"), "app:•••••@h:9092");
    }

    #[test]
    fn given_password_parameters_when_masked_then_each_one_is_whatever_its_case() {
        assert_eq!(
            masked("postgres://h/db?password=a&Password=b&PWD=c&sslPassword=d&user=app&passwd=e"),
            "postgres://h/db?password=•••••&Password=•••••&PWD=•••••&sslPassword=•••••&user=app&passwd=•••••"
        );
        assert_eq!(
            masked("postgres://h:5432/db?password=a@b&sslmode=disable"),
            "postgres://h:•••••&sslmode=disable"
        );
        assert_eq!(masked("sqlite:a:b@c.db?mode=ro"), "sqlite:a:b@c.db?mode=ro");
        assert_eq!(
            masked("postgres://h/db?password={{pw}}&password="),
            "postgres://h/db?password={{pw}}&password="
        );
    }

    #[test]
    fn given_a_password_past_the_login_in_any_spelling_when_masked_then_it_does_not_show() {
        for (url, shown) in [
            (
                "redis://h:6379/0?auth=X&db=1",
                "redis://h:6379/0?auth=•••••&db=1",
            ),
            (
                "postgres://h/db?pass%77ord=X",
                "postgres://h/db?pass%77ord=•••••",
            ),
            ("redis://h:6379/0#X", "redis://h:6379/0#•••••"),
            (
                "postgres://h/db?a=1#password=X&Y",
                "postgres://h/db?a=1#•••••",
            ),
            (
                "sqlserver://h:1433;user=sa;password=X;Y=1&Z",
                "sqlserver://h:1433;user=sa;password=•••••",
            ),
            ("postgres://h/db?author=X", "postgres://h/db?author=X"),
            ("sqlite:a;password=b#c.db", "sqlite:a;password=b#c.db"),
        ] {
            assert_eq!(masked(url), shown, "{url}");
            assert_eq!(masked(shown), shown, "masked twice");
        }
    }

    #[test]
    fn given_a_written_url_when_resolved_then_each_variable_is_read_once_and_no_password_shows() {
        let draws = std::cell::Cell::new(0);
        let resolve = |text: &str| -> Result<String, String> {
            if text.contains("{{unset}}") {
                return Err(format!("unset in {text}"));
            }
            let mut text = text
                .replace("{{pw}}", "SEC&TAIL")
                .replace("{{blank}}", "")
                .replace("{{host}}", "h");
            while text.contains("{{$guid}}") {
                draws.set(draws.get() + 1);
                text = text.replacen("{{$guid}}", &draws.get().to_string(), 1);
            }
            Ok(text)
        };
        let read = |url: &str| ResolvedUrl::read(url, resolve);

        let url = read("mysql://{{host}}/db?password={{pw}}&x={{$guid}}").unwrap();
        assert_eq!(url.as_str(), "mysql://h/db?password=SEC&TAIL&x=1");
        assert_eq!(url.shown(), "mysql://h/db?password=•••••&x=1");
        assert_eq!(format!("{url:?}"), "\"mysql://h/db?password=•••••&x=1\"");
        assert_eq!(
            read("mysql://app:{{blank}}@{{host}}/db").unwrap().shown(),
            "mysql://app:@h/db"
        );
        assert_eq!(
            read("mysql://app:{{pw}}@{{unset}}/db").unwrap_err(),
            "unset in mysql://app:{{pw}}@{{unset}}/db"
        );
    }

    #[test]
    fn given_a_url_when_read_then_only_a_password_that_broke_it_brings_the_advice() {
        for (url, broken) in [
            ("mysql://app@h:33o6/db", false),
            ("mysql://app:@h:33o6/db", false),
            ("mysql://app:pw@h:33o6/db", false),
            ("mysql://app:pw@[::1]/db", false),
            ("mysql://app:p@w@h:1/db", false),
            ("mysql://app:p&w@h:1/db", false),
            ("mysql://app:p:w@h:1/db", false),
            ("mysql://app:p%w@h:1/db", false),
            ("mysql://app:s/3@h:1/db", true),
            ("mysql://app:s?3@h:1/db", true),
            ("mysql://app:s#3@h:1/db", true),
            ("mysql://app:12?3@h:1/db", true),
            ("mysql://h:1/db@b", false),
            ("mysql://app@h:33o6/db@b", false),
            ("sqlite:a@b.db", false),
            ("postgres://app@h:1/db?application_name=a@b", false),
            ("postgres://h:1?application_name=a@b", false),
            ("postgres://h:33o6/db?application_name=a@b", false),
        ] {
            let read = ResolvedUrl::literal(url);
            assert_eq!(read.advice().is_some(), broken, "{url}");
            assert_eq!(read.as_str(), url);
        }
    }

    #[test]
    fn given_a_drivers_words_when_shown_then_only_pieces_of_a_broken_password_are_masked() {
        let broken = ResolvedUrl::literal("mysql://app:root/3x@h:1/db");
        assert_eq!(
            broken.cause("no host app:root, not rooted, at /3x@h"),
            "no host app:•••••, not rooted, at /•••••@h"
        );
        let plain = ResolvedUrl::literal("mysql://root:root@h:1/db");
        assert_eq!(
            plain.cause("Access denied for user 'root'"),
            "Access denied for user 'root'"
        );
    }

    #[test]
    fn given_a_token_password_when_a_run_shows_the_url_then_it_is_masked_too() {
        assert_eq!(
            masked_login("mysql://app:{{pw}}@h/db"),
            "mysql://app:•••••@h/db"
        );
        assert_eq!(
            password_tokens("mysql://{{user}}:{{pw}}@{{host}}/{{db}}?password={{other}}"),
            ["pw", "other"]
        );
    }

    #[test]
    fn given_a_masked_url_when_another_part_is_typed_then_its_passwords_come_back() {
        let current = "postgres://app:a/b@h/db?sslpassword=c&x=1";
        let typed = masked(current).replace("@h", "@h2");
        assert_eq!(
            unmasked(&typed, current),
            "postgres://app:a/b@h2/db?sslpassword=c&x=1"
        );
        assert_eq!(
            unmasked("mysql://app:new@h/db", current),
            "mysql://app:new@h/db"
        );
        for (current, typed, kept) in [
            (
                "mysql://app:pw@h/db#part",
                "mysql://app:•••••@h/db",
                "mysql://app:pw@h/db",
            ),
            (
                "mysql://app:pw@h/db?auth=x&a=1",
                "mysql://app:•••••@h/db?a=1",
                "mysql://app:pw@h/db?a=1",
            ),
            (
                "mysql://app:pw@h/db?auth=x",
                "mysql://app@h/db?auth=•••••",
                "mysql://app@h/db?auth=x",
            ),
            (
                "mysql://h/db?pwd=x&pwd=y",
                "mysql://h/db?pwd=•••••",
                "mysql://h/db?pwd=•••••",
            ),
        ] {
            assert_eq!(unmasked(typed, current), kept, "{typed}");
        }
    }

    #[test]
    fn given_a_password_that_reads_as_a_port_when_split_for_showing_then_there_are_no_fields() {
        assert_eq!(shown_parts("mysql://app:s/3@db.example:3306/shop"), None);
        assert_eq!(shown_parts("mysql://app:5/3@db.example:3306/shop"), None);
        let parts = shown_parts("mysql://app:s3cret@db.example:3306/shop").unwrap();
        assert_eq!(parts.host, "db.example");
    }

    #[test]
    fn given_connection_names_when_a_password_moves_then_the_variable_is_camel_case_pw() {
        assert_eq!(password_variable("orders_db"), "ordersPw");
        assert_eq!(password_variable("risk-tidb"), "riskTidbPw");
        assert_eq!(password_variable("shop"), "shopPw");
        assert_eq!(password_variable("Ledger DB"), "ledgerPw");
        assert_eq!(password_variable("db"), "dbPw");
    }

    #[test]
    fn given_text_with_tokens_when_listed_then_each_name_comes_once_in_order() {
        assert_eq!(
            token_names("{{a}}x{{ b }}{{a}}"),
            vec!["a".to_owned(), "b".to_owned()]
        );
        assert_eq!(token_name(" {{ db }} "), Some("db"));
        assert_eq!(token_name("{{a}}{{b}}"), None);
    }
}
