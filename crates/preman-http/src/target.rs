//! `http/target.ts`: which absolute URL a request calls.

use preman_errors::PremanError;
use url::Url;

/// `HttpTarget`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpTarget {
    /// `scheme://host[:port]` actually used.
    pub origin: String,
    pub tls: bool,
    /// Human-readable provenance, printed before the call.
    pub source: String,
}

/// Which schemes a url may have: HTTP's, or a WebSocket's, which starts as an HTTP request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Schemes {
    #[default]
    Http,
    /// `ws` and `wss`. `http` and `https` are taken as those two, as Postman does.
    WebSocket,
}

impl Schemes {
    fn default_prefix(self) -> &'static str {
        match self {
            Schemes::Http => "http://",
            Schemes::WebSocket => "ws://",
        }
    }

    fn named(self, tls: bool) -> &'static str {
        match (self, tls) {
            (Schemes::Http, false) => "http",
            (Schemes::Http, true) => "https",
            (Schemes::WebSocket, false) => "ws",
            (Schemes::WebSocket, true) => "wss",
        }
    }

    /// Gives `url` the scheme of this family it stands for; false when it stands for none.
    pub(crate) fn adopt(self, url: &mut Url) -> bool {
        let tls = match (self, url.scheme()) {
            (_, "http") | (Schemes::WebSocket, "ws") => false,
            (_, "https") | (Schemes::WebSocket, "wss") => true,
            _ => return false,
        };
        url.set_scheme(self.named(tls)).is_ok()
    }

    pub(crate) fn unsupported(self, message: String) -> PremanError {
        PremanError::new(message).with_details([match self {
            Schemes::Http => "only http and https are supported",
            Schemes::WebSocket => "only ws, wss, http and https are supported",
        }])
    }
}

/// Whether a url of either family is reached over TLS.
pub(crate) fn uses_tls(url: &Url) -> bool {
    matches!(url.scheme(), "https" | "wss")
}

/// `ResolveHttpUrlOptions`.
#[derive(Debug, Clone, Default)]
pub struct ResolveHttpUrlOptions {
    pub raw_url: String,
    pub override_url: Option<String>,
    pub tls_override: Option<bool>,
    pub schemes: Schemes,
}

/// `ResolvedHttpUrl`.
#[derive(Debug, Clone)]
pub struct ResolvedHttpUrl {
    pub url: Url,
    pub target: HttpTarget,
    pub warnings: Vec<String>,
}

const OVERRIDE_SOURCE: &str = "--url";
const REQUEST_SOURCE: &str = "request url";

/// `/^[a-z][a-z0-9+.-]*:\/\//i`, answering the length of the match.
fn scheme_prefix(text: &str) -> Option<usize> {
    let (scheme, _) = text.split_once("://")?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    valid.then_some(scheme.len() + 3)
}

/// `pathPortion`: path, query and fragment, without parsing the URL.
pub fn path_portion(raw_url: &str) -> String {
    let trimmed = super::headers::js_trim(raw_url);
    let without_scheme = &trimmed[scheme_prefix(trimmed).unwrap_or(0)..];
    match without_scheme.find('/') {
        Some(slash) => without_scheme[slash..].to_string(),
        None => match without_scheme.find('?') {
            Some(query) => format!("/{}", &without_scheme[query..]),
            None => "/".to_string(),
        },
    }
}

fn missing_origin(raw_url: &str, schemes: Schemes) -> PremanError {
    if schemes == Schemes::WebSocket {
        return PremanError::new(format!(
            "could not determine a WebSocket server from \"{raw_url}\""
        ))
        .with_details([
            "the url has no scheme or host after interpolation",
            "set the variable the url starts with in the environment, or pass --url <origin>",
        ]);
    }
    PremanError::new(format!(
        "could not determine an HTTP origin from \"{raw_url}\""
    ))
    .with_details([
        "the url has no scheme or host after interpolation",
        "set the base url variable in the environment (e.g. admin_http_url), or pass --url <origin>",
    ])
}

/// `url.search`: empty for no query and for a bare `?`.
pub fn search(url: &Url) -> String {
    match url.query() {
        Some(query) if !query.is_empty() => format!("?{query}"),
        _ => String::new(),
    }
}

/// `parseAbsolute`.
fn parse_absolute(raw: &str, label: &str, schemes: Schemes) -> Result<Url, PremanError> {
    let text = if scheme_prefix(raw).is_some() {
        raw.to_string()
    } else {
        format!("{}{raw}", schemes.default_prefix())
    };
    let mut url = Url::parse(&text)
        .map_err(|_| PremanError::new(format!("{label} \"{raw}\" is not a valid url")))?;
    if !schemes.adopt(&mut url) {
        return Err(schemes.unsupported(format!(
            "{label} \"{raw}\" uses an unsupported scheme {}:",
            url.scheme()
        )));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(missing_origin(raw, schemes));
    }
    Ok(url)
}

/// `resolveHttpUrl`: `--url` replaces the origin only; otherwise the URL must be absolute.
pub fn resolve_http_url(options: &ResolveHttpUrlOptions) -> Result<ResolvedHttpUrl, PremanError> {
    let mut warnings = Vec::new();
    let raw = super::headers::js_trim(&options.raw_url);
    let override_url = options
        .override_url
        .as_deref()
        .map(super::headers::js_trim)
        .unwrap_or("");

    let (mut url, source) = if !override_url.is_empty() {
        let base = parse_absolute(override_url, OVERRIDE_SOURCE, options.schemes)?;
        let base_search = search(&base);
        if base.path() != "/" || !base_search.is_empty() {
            warnings.push(format!(
                "--url path \"{}{base_search}\" ignored; the request's own path is used",
                base.path()
            ));
        }
        let origin = Url::parse(&base.origin().ascii_serialization())
            .map_err(|e| PremanError::new(format!("TypeError: {e}")))?;
        let url = origin
            .join(&path_portion(raw))
            .map_err(|_| PremanError::new("TypeError: Invalid URL"))?;
        (url, OVERRIDE_SOURCE)
    } else {
        // A leading slash means the origin never resolved, so scheme-sniff first:
        // prefixing `http://` here would turn `/api/v1/login` into the host `api`.
        if raw.is_empty() || raw.starts_with('/') {
            return Err(missing_origin(raw, options.schemes));
        }
        (
            parse_absolute(raw, REQUEST_SOURCE, options.schemes)?,
            REQUEST_SOURCE,
        )
    };

    if let Some(tls) = options.tls_override {
        // Always succeeds between special schemes.
        let _ = url.set_scheme(options.schemes.named(tls));
    }

    let target = HttpTarget {
        origin: url.origin().ascii_serialization(),
        tls: uses_tls(&url),
        source: source.to_string(),
    };
    Ok(ResolvedHttpUrl {
        url,
        target,
        warnings,
    })
}
