//! A Confluent-compatible schema registry, read only: the schema a subject's latest version or an
//! id names, and how many subjects there are. preman never registers a schema (record 124).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use preman_errors::{Exit, PremanError};
use preman_http::headers::KeyValue;
use preman_http::invoke::{HttpInvokeOptions, invoke_http};
use preman_sql_url::masked;
use preman_tls::certs::TlsCertOptions;
use serde_json::Value;
use url::Url;

const GET: &str = "GET";
const AUTHORIZATION: &str = "Authorization";
const BASIC_SCHEME: &str = "Basic ";
const PERCENT_RADIX: u32 = 16;
/// `%` and two hex digits.
const PERCENT_ESCAPE_LEN: usize = 3;
const SUBJECTS: &str = "subjects";
const VERSIONS: &str = "versions";
const LATEST: &str = "latest";
const SCHEMAS: &str = "schemas";
const IDS: &str = "ids";
/// A registry leaves `schemaType` out for Avro.
const AVRO_SCHEMA_TYPE: &str = "AVRO";

/// One schema as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrySchema {
    pub id: u32,
    pub schema: String,
}

/// Where the registry is and how to reach it.
pub struct Registry<'a> {
    pub url: &'a str,
    pub tls_certs: &'a TlsCertOptions,
    pub timeout_ms: u64,
}

impl Registry<'_> {
    /// The latest version of `subject`.
    pub async fn latest(&self, subject: &str) -> Result<RegistrySchema, PremanError> {
        let url = self.endpoint(&[SUBJECTS, subject, VERSIONS, LATEST])?;
        let body = self.get(url).await?;
        let id = body
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok())
            .ok_or_else(|| malformed(&format!("subject \"{subject}\"")))?;
        Ok(RegistrySchema {
            id,
            schema: schema_text(&body, &format!("subject \"{subject}\""))?,
        })
    }

    /// The schema registered under `id`.
    pub async fn by_id(&self, id: u32) -> Result<RegistrySchema, PremanError> {
        let url = self.endpoint(&[SCHEMAS, IDS, &id.to_string()])?;
        let body = self.get(url).await?;
        Ok(RegistrySchema {
            id,
            schema: schema_text(&body, &format!("schema id {id}"))?,
        })
    }

    /// How many subjects the registry lists to this login.
    pub async fn subjects(&self) -> Result<usize, PremanError> {
        let endpoint = self.endpoint(&[SUBJECTS])?;
        let body = self.get_as(endpoint, &self.shown()?).await?;
        body.as_array().map(Vec::len).ok_or_else(|| {
            PremanError::new("the schema registry's answer is not a list of subjects")
                .with_exit_code(Exit::Transport)
        })
    }

    /// The URL without a login in it, for a message.
    pub fn shown(&self) -> Result<String, PremanError> {
        self.endpoint(&[]).map(|(url, _)| shown_url(url.as_str()))
    }

    /// The URL to ask, without its userinfo, and the Basic login the userinfo stood for. A hosted
    /// registry is often written `https://key:secret@host`; the secret must reach the registry
    /// and never an error message, a report or history.
    fn endpoint(&self, segments: &[&str]) -> Result<(Url, Option<KeyValue>), PremanError> {
        let mut url = Url::parse(self.url.trim()).map_err(|error| {
            PremanError::new(format!(
                "the schema registry URL \"{}\" is not a URL: {error}",
                past_userinfo(&shown_url(self.url.trim()))
            ))
        })?;
        let login = basic_login(&url);
        // Only fails for a URL that cannot have userinfo, and then it has none.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        let shown = shown_url(url.as_str());
        url.path_segments_mut()
            .map_err(|()| {
                PremanError::new(format!(
                    "the schema registry URL \"{shown}\" cannot have a path"
                ))
            })?
            .pop_if_empty()
            .extend(segments);
        Ok((url, login))
    }

    async fn get(&self, endpoint: (Url, Option<KeyValue>)) -> Result<Value, PremanError> {
        let shown = shown_url(endpoint.0.as_str());
        self.get_as(endpoint, &shown).await
    }

    /// `shown` is the URL an error names.
    async fn get_as(
        &self,
        (url, login): (Url, Option<KeyValue>),
        shown: &str,
    ) -> Result<Value, PremanError> {
        let result = invoke_http(HttpInvokeOptions {
            url,
            method: GET.to_owned(),
            headers: login.into_iter().collect(),
            body: None,
            timeout_ms: self.timeout_ms,
            jar: None,
            max_redirects: None,
            tls_certs: self.tls_certs,
            signal: None,
            stream: None,
            pool: None,
        })
        .await;
        if !result.message.is_empty() {
            return Err(PremanError::new(format!(
                "the schema registry could not be reached at {shown}"
            ))
            .with_details([result.message])
            .with_exit_code(Exit::Transport));
        }
        if !result.ok {
            return Err(PremanError::new(format!(
                "the schema registry answered {} {} for {shown}",
                result.status_code, result.status_message
            ))
            .with_details([result.body])
            .with_exit_code(Exit::Transport));
        }
        serde_json::from_str(&result.body).map_err(|error| {
            PremanError::new(format!(
                "the schema registry's answer for {shown} is not JSON: {error}"
            ))
            .with_exit_code(Exit::Transport)
        })
    }
}

fn basic_login(url: &Url) -> Option<KeyValue> {
    if url.username().is_empty() && url.password().is_none() {
        return None;
    }
    let pair = format!(
        "{}:{}",
        percent_decode(url.username()),
        percent_decode(url.password().unwrap_or_default())
    );
    Some(KeyValue {
        key: AUTHORIZATION.to_owned(),
        value: format!("{BASIC_SCHEME}{}", STANDARD.encode(pair)),
        disabled: None,
    })
}

/// The url crate keeps userinfo percent-encoded; the login is the text it stands for.
fn percent_decode(part: &str) -> String {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .filter(|pair| pair.iter().all(u8::is_ascii_hexdigit))
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, PERCENT_RADIX).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                index += PERCENT_ESCAPE_LEN;
            }
            None => {
                out.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A URL as a message names it: where the registry is, without the parameters or the fragment, and
/// without a password that stood before them.
fn shown_url(url: &str) -> String {
    let shown = masked(url);
    shown
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_owned()
}

/// A URL that does not parse, shown from past its last `@`, where a secret would end.
fn past_userinfo(raw: &str) -> &str {
    raw.rsplit_once('@').map_or(raw, |(_, rest)| rest)
}

fn schema_text(body: &Value, what: &str) -> Result<String, PremanError> {
    if let Some(kind) = body.get("schemaType").and_then(Value::as_str)
        && kind != AVRO_SCHEMA_TYPE
    {
        return Err(PremanError::new(format!(
            "the schema registry's {what} is a {kind} schema; preman encodes Avro values only"
        )));
    }
    body.get("schema")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| malformed(what))
}

fn malformed(what: &str) -> PremanError {
    PremanError::new(format!(
        "the schema registry's answer for {what} has no schema"
    ))
    .with_exit_code(Exit::Transport)
}
