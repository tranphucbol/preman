//! What an agent reads of a credential in a url or a header (record 153): the name, and the mask in
//! place of the value. Every answer and every refusal goes through here, in `Server::serve`, so a
//! tool cannot forget it. What the window, the CLI and the history hold does not change.
//!
//! An agent that sends a masked text back must not write the mask over the credential: `restored`
//! puts the value back where the line is unchanged, and `refuse_mask` refuses the rest.

use std::collections::HashMap;

use preman_yaml::parse::{Kind, Mode, Node, parse_document};
use protocol::history::{HistoryRow, MASK};
use protocol::mcp::McpTextEdit;
use serde_json::{Map, Value, json};

use super::headers::{
    in_json, in_json_headers, is_hidden, is_hidden_param, is_open, is_open_header, mask_command, mask_headers, template,
};
use super::tools::Refusal;

/// Fields that hold one url, so a value in it ends at `&` or `#` and nowhere else.
const URL_FIELDS: [&str; 2] = ["url", "target"];
/// The words of a command, of which one is the url.
const WORDS_FIELD: &str = "words";
const SCHEME_END: &str = "://";
/// Fields that hold a query without its `?`.
const QUERY_FIELD: &str = "query";
const CONSOLE_FIELD: &str = "console";
const TEMPLATE_OPEN: &str = "{{";
const TEMPLATE_CLOSE: &str = "}}";
/// How a shell writes a `'` inside a `'…'` word, as `as_command` does.
const SHELL_QUOTE: &str = "'\\''";
const QUOTES: [char; 3] = ['"', '\'', '`'];
/// Ends of a sentence around a url, which are not the value's.
const AFTER_A_URL: [char; 7] = [')', ']', '}', ',', '.', ';', ':'];
/// The window an answer to `search` shows of a line, as the engine cuts it.
const PREVIEW_LIMIT: usize = 160;
const PREVIEW_LEAD: usize = 24;

const QUERY_PARAMS: &str = "queryParams";
/// Parts of a request file that name a header.
const HEADER_PARTS: [&str; 2] = ["headers", "metadata"];
const AUTH: &str = "auth";
/// Before a url an error repeats, which may lack its scheme.
const NAMED_URL: &str = "url \"";
/// How far around a url its quotes are looked for, and how long a login may be. An answer can be one
/// line of megabytes with thousands of urls.
const NEAR_BYTES: usize = 8 * 1024;
/// How often the bytes of a text may be read for logins. Only a text made to be slow needs more, and
/// what is left of it is masked.
const WORK_PER_BYTE: usize = 4;
/// The mask of a connection's password, which is the shorter one: a text that holds [`MASK`] holds it.
const SHORT_MASK: &str = "•••••";
const MASK_BACK: &str = "the text holds ••••••, which stands for a value preman keeps from agents";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Text,
    /// The text is one url.
    Url,
    /// The text is a query.
    Query,
}

/// `%26`, `%2526` and so on: the length, and how many times it was encoded.
fn encoded(rest: &str, codes: &[&str]) -> Option<(usize, usize)> {
    let mut at = rest.strip_prefix('%').map(|_| 1)?;
    let mut depth = 1;
    while rest[at..].starts_with("25") {
        at += 2;
        depth += 1;
    }
    let code = rest.get(at..at + 2)?;
    codes
        .iter()
        .any(|wanted| code.eq_ignore_ascii_case(wanted))
        .then_some((at + 2, depth))
}

/// `\u0026`, as JSON may write a character.
fn escaped(rest: &str, codes: &[&str]) -> Option<usize> {
    let code = rest.strip_prefix("\\u00")?.get(..2)?;
    codes
        .iter()
        .any(|wanted| code.eq_ignore_ascii_case(wanted))
        .then_some(6)
}

/// A `?`, `&` or `#` here, in any of its spellings: its length, and how often it was encoded.
fn separator(rest: &str) -> Option<(usize, usize)> {
    const CODES: [&str; 3] = ["3f", "26", "23"];
    if rest.starts_with("&amp;") {
        return Some((5, 0));
    }
    if rest.starts_with(['?', '&', '#']) {
        return Some((1, 0));
    }
    escaped(rest, &CODES)
        .map(|length| (length, 0))
        .or_else(|| encoded(rest, &CODES))
}

fn equals(rest: &str) -> Option<(usize, usize)> {
    if rest.starts_with('=') {
        return Some((1, 0));
    }
    escaped(rest, &["3d"])
        .map(|length| (length, 0))
        .or_else(|| encoded(rest, &["3d"]))
}

fn next_char(rest: &str) -> usize {
    rest.chars().next().map_or(1, char::len_utf8)
}

/// A name as its writer meant it: `access%5Ftoken` is `access_token`.
fn decoded(name: &str) -> String {
    let mut text = name.to_owned();
    // Twice encoded is as far as a url in a url goes; more passes change nothing.
    for _ in 0..3 {
        let mut bytes = Vec::with_capacity(text.len());
        let mut rest = text.as_bytes();
        while let Some((first, after)) = rest.split_first() {
            let code = (*first == b'%')
                .then(|| after.get(..2))
                .flatten()
                .and_then(|code| std::str::from_utf8(code).ok())
                .and_then(|code| u8::from_str_radix(code, 16).ok());
            bytes.push(code.unwrap_or(*first));
            rest = if code.is_some() { &after[2..] } else { after };
        }
        let next = String::from_utf8_lossy(&bytes).into_owned();
        if next == text {
            break;
        }
        text = next;
    }
    text
}

/// The name that starts here and the `=` after it: where the value starts, and how often the `=` was
/// encoded.
fn name(rest: &str) -> Option<(&str, usize, usize)> {
    let mut at = 0;
    while at < rest.len() {
        let here = &rest[at..];
        if let Some((length, depth)) = equals(here) {
            return Some((&rest[..at], at + length, depth));
        }
        if separator(here).is_some() || here.starts_with(['"', '\'', '<', '>', '`', '\\', '/']) {
            return None;
        }
        let next = next_char(here);
        if here.starts_with(char::is_whitespace) {
            return None;
        }
        at += next;
    }
    None
}

/// The quote that opens right before the url `before` ends in, when it is still open. Only the last of
/// each kind can be: one that does not open a url closed what came before.
fn quote_before(before: &str) -> Option<char> {
    let near = before.floor_char_boundary(before.len().saturating_sub(NEAR_BYTES));
    let line = before[near..].rsplit('\n').next().unwrap_or_default();
    let last = |quote: char| {
        let mut line = line;
        loop {
            let at = line.rfind(quote)?;
            if !line[..=at].ends_with(SHELL_QUOTE) {
                return Some((at, quote));
            }
            line = &line[..at + 1 - SHELL_QUOTE.len()];
        }
    };
    QUOTES
        .into_iter()
        .filter_map(last)
        .filter(|(at, _)| opens_a_url(&line[at + 1..]))
        .max()
        .map(|(_, quote)| quote)
}

fn opens_a_url(text: &str) -> bool {
    text.starts_with(['/', '?']) || text.starts_with(TEMPLATE_OPEN) || starts_a_url(text)
}

fn starts_a_url(text: &str) -> bool {
    text.split_once(SCHEME_END)
        .is_some_and(|(scheme, _)| scheme.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Whether `quote` closes on this line.
fn closes(rest: &str, quote: char) -> bool {
    let near = &rest[..rest.floor_char_boundary(NEAR_BYTES)];
    let line = near.split('\n').next().unwrap_or_default();
    line.replace(SHELL_QUOTE, "").contains(quote)
}

/// Where the value that starts here ends. `before` is the text up to it.
fn value_end(before: &str, rest: &str, shape: Shape, depth: usize) -> usize {
    // Quotes say how far a url goes, so a space does not end one inside them.
    let quote = (shape == Shape::Text)
        .then(|| quote_before(before))
        .flatten()
        .filter(|quote| closes(rest, *quote));
    let mut at = 0;
    while at < rest.len() {
        let here = &rest[at..];
        if let Some(length) = template(here) {
            at += length;
            continue;
        }
        // A `?` may stand in a value; a separator encoded more often than the `=` is the value's.
        let ends = separator(here).is_some_and(|(_, of)| of <= depth)
            && !here.starts_with('?')
            && escaped(here, &["3f"]).is_none()
            && encoded(here, &["3f"]).is_none();
        if ends {
            return at;
        }
        if shape == Shape::Text {
            if here.starts_with(SHELL_QUOTE) {
                at += SHELL_QUOTE.len();
                continue;
            }
            if let Some(quote) = quote {
                if here.trim_start_matches('\\').starts_with(quote) || here.starts_with("\\n") {
                    return at;
                }
            } else if ends_a_word(here) {
                return at - trailing(&rest[..at]);
            }
        }
        at += next_char(here);
    }
    if shape == Shape::Text { at - trailing(rest) } else { at }
}

/// What a url in running text stops at, written as it is or as JSON writes it.
fn ends_a_word(here: &str) -> bool {
    ["\\\"", "\\n", "\\r", "\\t"]
        .iter()
        .any(|escape| here.starts_with(escape))
        || escaped(here, &["22", "27", "3c", "3e", "0a", "0d", "20"]).is_some()
        || here.starts_with(['<', '>'])
        || here.starts_with(QUOTES)
        || here.starts_with(char::is_whitespace)
}

/// The punctuation after a url at the end of `value`, a template's braces not among it.
fn trailing(value: &str) -> usize {
    let kept = value.trim_end_matches(AFTER_A_URL);
    let kept = if value[..].ends_with(TEMPLATE_CLOSE) {
        value
    } else {
        kept
    };
    value.len() - kept.len()
}

/// `plain` here, in any of its spellings: its length, and how often it was encoded.
fn mark(rest: &str, plain: char, code: &str) -> Option<(usize, usize)> {
    if rest.starts_with(plain) {
        return Some((plain.len_utf8(), 0));
    }
    escaped(rest, &[code])
        .map(|length| (length, 0))
        .or_else(|| encoded(rest, &[code]))
}

/// The `//` of `://` here, a `/` perhaps written `\/` as some JSON has it.
fn slashes(rest: &str, depth: usize) -> Option<usize> {
    let mut at = 0;
    for _ in 0..2 {
        at += usize::from(rest[at..].starts_with("\\/"));
        let (length, _) = mark(&rest[at..], '/', "2f").filter(|(_, of)| *of == depth)?;
        at += length;
    }
    Some(at)
}

/// Where the password is in the login of the url whose server starts at `start`. `work` grows by the
/// bytes it read.
fn password(text: &str, start: usize, shape: Shape, depth: usize, work: &mut usize) -> Option<(usize, usize)> {
    let quote = (shape == Shape::Text)
        .then(|| quote_before(&text[..start]))
        .flatten()
        .filter(|quote| closes(&text[start..], *quote));
    let is = |here: &str, plain, code| mark(here, plain, code).is_some_and(|(_, of)| of <= depth);
    let (mut colon, mut login_end, mut server_end) = (None, None, None);
    let mut at = start;
    let near = text.len().min(start + NEAR_BYTES);
    while at < near {
        let here = &text[at..];
        if let Some(length) = template(here) {
            at += length;
            continue;
        }
        let word_ends = shape == Shape::Text
            && match quote {
                Some(quote) => here.trim_start_matches('\\').starts_with(quote) || here.starts_with("\\n"),
                None => ends_a_word(here),
            };
        if word_ends || (depth > 0 && here.starts_with('&')) {
            break;
        }
        if server_end.is_none() && (is(here, '/', "2f") || is(here, '?', "3f") || is(here, '#', "23")) {
            // `user:pa/ss@host`: a port that is no port is the start of a password with a `/` in it.
            let port = colon.map_or("", |from: usize| &text[from..at]);
            let is_port = port.chars().all(|c| c.is_ascii_digit()) || port.contains(TEMPLATE_OPEN);
            if login_end.is_some() || is_port || text[start..].starts_with('[') {
                break;
            }
            server_end = Some(at);
        }
        if colon.is_none()
            && let Some((length, _)) = mark(here, ':', "3a").filter(|(_, of)| *of == depth)
        {
            colon = Some(at + length);
        }
        if mark(here, '@', "40").is_some_and(|(_, of)| of == depth) {
            login_end = Some(at);
        }
        at += next_char(here);
    }
    *work += at - start;
    let range = (colon?, login_end?);
    (range.0 < range.1 && !is_open(&text[range.0..range.1])).then_some(range)
}

/// Where the passwords of `user:password@` are.
fn passwords(text: &str, shape: Shape) -> Vec<(usize, usize)> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let here = &text[at..];
        let scheme = mark(here, ':', "3a")
            .and_then(|(length, depth)| Some((at + length + slashes(&here[length..], depth)?, depth)));
        starts.extend(scheme);
        at += next_char(here);
    }
    if shape == Shape::Url && starts.is_empty() {
        starts.push((0, 0));
    }
    let named = text.match_indices(NAMED_URL).map(|(at, _)| at + NAMED_URL.len());
    starts.extend(named.filter(|at| !starts_a_url(&text[*at..])).map(|at| (at, 0)));
    starts.sort_unstable();
    let mut out = Vec::new();
    let mut work = 0;
    for (start, depth) in starts {
        out.extend(password(text, start, shape, depth, &mut work));
        if work > NEAR_BYTES * 128 + text.len() * WORK_PER_BYTE {
            out.push((start, text.len()));
            break;
        }
    }
    out
}

/// Where the values to hide are in `text`, in order and apart.
fn hidden(text: &str, shape: Shape) -> Vec<(usize, usize)> {
    let mut all = in_query(text, shape);
    if shape != Shape::Query {
        all.extend(passwords(text, shape));
    }
    if shape == Shape::Text {
        all.extend(in_json_headers(text));
    }
    apart(all)
}

/// The ranges in order, those that touch as one.
fn apart(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (from, to) in ranges {
        match out.last_mut() {
            Some(last) if from < last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// Where the credentials of a url's query are.
fn in_query(text: &str, shape: Shape) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut start = shape == Shape::Query;
    while at < text.len() {
        if !start {
            let Some((length, _)) = separator(&text[at..]) else {
                at += next_char(&text[at..]);
                continue;
            };
            at += length;
        }
        start = false;
        let Some((name, value, depth)) = name(&text[at..]) else {
            continue;
        };
        if !is_hidden_param(&decoded(name)) {
            continue;
        }
        let from = at + value;
        let to = from + value_end(&text[..from], &text[from..], shape, depth);
        if !is_open(&text[from..to]) {
            out.push((from, to));
        }
        at = to;
    }
    out
}

/// `text` from byte `start` on, with the mask over each value; one that begins before `start` shows
/// as the mask alone.
fn covered(text: &str, start: usize, values: &[(usize, usize)]) -> String {
    let mut out = String::with_capacity(text.len() - start);
    let mut copied = start;
    for (from, to) in values.iter().filter(|(_, to)| *to > start) {
        out.push_str(&text[copied..(*from).max(copied)]);
        out.push_str(MASK);
        copied = *to;
    }
    out.push_str(&text[copied..]);
    out
}

fn scan(text: &str, shape: Shape) -> String {
    covered(text, 0, &hidden(text, shape))
}

/// `text` with the credentials in the urls and the headers it holds masked.
pub(super) fn masked_text(text: &str) -> String {
    scan(text, Shape::Text)
}

/// `text` masked as what comes after `before` in one longer text.
pub(super) fn masked_after(before: &str, text: &str) -> String {
    let whole = format!("{before}{text}");
    covered(&whole, before.len(), &hidden(&whole, Shape::Text))
}

/// Masks every string of an answer, whatever tool made it.
pub(super) fn mask_answer(value: &mut Value) {
    mask_under(value, "", false);
}

fn mask_under(value: &mut Value, field: &str, console: bool) {
    match value {
        Value::String(text) => {
            let is_url = URL_FIELDS.contains(&field) || (field == WORDS_FIELD && starts_a_url(text));
            let shape = if is_url {
                Shape::Url
            } else if field == QUERY_FIELD {
                Shape::Query
            } else {
                Shape::Text
            };
            let mut masked = scan(text, shape);
            if console {
                masked = covered(&masked, 0, &apart(in_json(&masked)));
            }
            *text = masked;
        }
        Value::Array(items) => items.iter_mut().for_each(|item| mask_under(item, field, console)),
        Value::Object(fields) => {
            mask_command(fields);
            let named = std::mem::take(fields);
            *fields = named
                .into_iter()
                .map(|(key, mut inner)| {
                    mask_headers(&key, &mut inner);
                    mask_under(&mut inner, &key, console || key == CONSOLE_FIELD);
                    (masked_text(&key), inner)
                })
                .collect::<Map<_, _>>();
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn scalar(node: &Node) -> Option<String> {
    matches!(node.kind, Kind::Scalar { .. })
        .then(|| node.value.js_string())
        .flatten()
}

fn at<'a>(node: &'a Node, key: &str) -> Option<&'a Node> {
    node.pair(key).map(|(_, value)| value)
}

/// The value nodes of a map or of `{key, value}` rows whose name `hides` picks.
fn secret_values<'a>(node: &'a Node, hides: fn(&str) -> bool, out: &mut Vec<&'a Node>) {
    match &node.kind {
        Kind::Map { pairs, .. } => {
            for (key, value) in pairs {
                if scalar(key).is_some_and(|key| hides(&decoded(&key))) {
                    out.push(value);
                }
            }
        }
        Kind::Seq { items, .. } => {
            for row in items {
                let secret = at(row, "key").and_then(scalar).is_some_and(|key| hides(&decoded(&key)));
                if let Some(value) = at(row, "value").filter(|_| secret) {
                    out.push(value);
                }
            }
        }
        Kind::Scalar { .. } | Kind::Alias => {}
    }
}

/// An API key's `{key, value, in}`, a map or rows.
fn credential<'a>(credentials: &'a Node, name: &str) -> Option<&'a Node> {
    match &credentials.kind {
        Kind::Map { .. } => at(credentials, name),
        Kind::Seq { items, .. } => items
            .iter()
            .find(|row| at(row, "key").and_then(scalar).as_deref() == Some(name))
            .and_then(|row| at(row, "value")),
        Kind::Scalar { .. } | Kind::Alias => None,
    }
}

/// The value of an API key, which goes out as a header or in the url's query under its name.
fn api_key(auth: &Node) -> Option<&Node> {
    if at(auth, "type").and_then(scalar).as_deref() != Some("apikey") {
        return None;
    }
    let credentials = at(auth, "credentials")?;
    let of = |name| credential(credentials, name);
    let secret = of("key").and_then(scalar).is_some_and(|key| is_hidden_param(&key));
    of("value").filter(|_| secret)
}

/// The credentials of a file's headers, parameters and auth, wherever in it they are: a Kafka
/// request has headers per message.
fn credentials<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
    match &node.kind {
        Kind::Map { pairs, .. } => {
            for (key, value) in pairs {
                let key = scalar(key).unwrap_or_default();
                if key == QUERY_PARAMS {
                    secret_values(value, is_hidden_param, out);
                } else if HEADER_PARTS.contains(&key.as_str()) {
                    secret_values(value, is_hidden, out);
                } else if key == AUTH {
                    // What the auth makes a header of: a token, or a login's password.
                    secret_values(value, is_hidden, out);
                    if let Some(credentials) = at(value, "credentials") {
                        secret_values(credentials, is_hidden, out);
                    }
                    out.extend(api_key(value));
                }
                credentials(value, out);
            }
        }
        Kind::Seq { items, .. } => items.iter().for_each(|item| credentials(item, out)),
        Kind::Scalar { .. } | Kind::Alias => {}
    }
}

/// A request's or a group's YAML as an agent reads it. It has as many lines as the file.
pub(super) fn masked_file(text: &str) -> String {
    let Some(root) = parse_document(text, Mode::Strict)
        .ok()
        .and_then(|document| document.root)
    else {
        return masked_text(&without_values(text));
    };
    let mut splices: Vec<(usize, usize, String)> = Vec::new();
    if let Some(url) = at(&root, "url")
        && let Some(value) = scalar(url)
    {
        let masked = scan(&value, Shape::Url);
        if masked != value {
            splices.push((url.start, url.end, json!(masked).to_string()));
        }
    }
    let mut values = Vec::new();
    credentials(&root, &mut values);
    for value in values {
        if value.end > value.start && scalar(value).is_some_and(|value| !is_open_header(&value)) {
            splices.push((value.start, value.end, json!(MASK).to_string()));
        }
    }
    splices.sort();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (start, end, shown) in splices {
        if start < copied {
            continue;
        }
        out.push_str(&text[copied..start]);
        out.push_str(&shown);
        out.push_str(&"\n".repeat(text[start..end].matches('\n').count()));
        copied = end;
    }
    out.push_str(&text[copied..]);
    masked_text(&out)
}

/// A text that does not parse says nothing about its parameters, headers and auth, so none of their
/// values show.
fn without_values(text: &str) -> String {
    let indent = |line: &str| line.len() - line.trim_start_matches([' ', '-']).len();
    let mut inside = None;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let field = line
            .trim_start_matches([' ', '-'])
            .split_once(':')
            .is_some_and(|(key, _)| [QUERY_PARAMS, AUTH].contains(&key) || HEADER_PARTS.contains(&key));
        if inside.is_some_and(|depth| indent(line) <= depth && !line.trim().is_empty()) {
            inside = None;
        }
        if inside.is_none() && !field {
            out.push_str(line);
            continue;
        }
        if field {
            inside = Some(indent(line));
        }
        let kept = line.trim_start_matches([' ', '-']).starts_with("key:");
        let value = line.find(':').map(|colon| colon + 1).filter(|_| !kept);
        match value.filter(|from| !is_open_header(line[*from..].trim().trim_matches(['"', '\'']))) {
            Some(from) => {
                out.push_str(&line[..from]);
                out.push(' ');
                out.push_str(&json!(MASK).to_string());
                out.push_str(if line.ends_with('\n') { "\n" } else { "" });
            }
            None => out.push_str(line),
        }
    }
    out
}

/// Whether a text an agent sends holds a mask.
pub(super) fn has_mask(text: &str) -> bool {
    text.contains(SHORT_MASK)
}

/// Refuses a text an agent sends that holds the mask: it would replace the credential.
pub(super) fn refuse_mask(text: &str) -> Result<(), Refusal> {
    if has_mask(text) {
        return Err(Refusal::new(MASK_BACK).with_details(vec![
            "write a {{variable}} for it, or leave that line out of the edit".to_owned(),
        ]));
    }
    Ok(())
}

/// Refuses an import without a name when its url has a login.
pub(super) fn refuse_unnamed_login(plan: &Value) -> Result<(), Refusal> {
    let url = plan["request"]["url"].as_str().unwrap_or_default();
    let named_after_it = plan["name"].as_str().is_some_and(|name| name.contains('@'));
    if named_after_it && !passwords(url, Shape::Url).is_empty() {
        return Err(Refusal::new("a url with a login needs a `name`")
            .with_details(vec!["give it a `name`".to_owned()]));
    }
    Ok(())
}

/// `sent` with each masked line of `original` as the file has it. A masked line that is not one of
/// them is refused: which value it stands for would be a guess.
pub(super) fn restored(sent: &str, original: &str) -> Result<String, Refusal> {
    if !has_mask(sent) {
        return Ok(sent.to_owned());
    }
    let shown = masked_file(original);
    let (shown, kept): (Vec<&str>, Vec<&str>) = (shown.lines().collect(), original.lines().collect());
    let mut by_place: HashMap<(&str, &str), Vec<&str>> = HashMap::new();
    let mut by_line: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut before = "";
    for (index, (line, value)) in shown.iter().zip(&kept).enumerate() {
        let line = line.trim();
        // A value over several lines is masked in its first; that line alone cannot be put back.
        let cut = shown.get(index + 1).is_some_and(|next| next.trim().is_empty())
            && kept.get(index + 1).is_some_and(|next| !next.trim().is_empty());
        if has_mask(line) && !cut {
            by_place.entry((before, line)).or_default().push(value.trim());
            by_line.entry(line).or_default().push(value.trim());
        }
        before = line;
    }
    let only = |values: Option<&Vec<&str>>| {
        let first = *values?.first()?;
        values?.iter().all(|value| *value == first).then(|| first.to_owned())
    };
    let mut out = String::with_capacity(sent.len());
    let mut before = "";
    for (index, line) in sent.split_inclusive('\n').enumerate() {
        let bare = line.trim();
        if has_mask(bare) {
            let value = only(by_place.get(&(before, bare)))
                .or_else(|| only(by_line.get(bare)))
                .ok_or_else(|| {
                    Refusal::new(MASK_BACK).with_details(vec![
                        format!("line {} is not as `read_request` gave it", index + 1),
                        "leave a line with ••••••, and the line above it, as they were, or write a {{variable}}"
                            .to_owned(),
                    ])
                })?;
            out.push_str(&line.replacen(bare, &value, 1));
        } else {
            out.push_str(line);
        }
        before = bare;
    }
    still_masked(sent, &out)?;
    Ok(out)
}

/// Refuses a text whose masked lines would not be masked any more, such as one that renames
/// `access_token` to `page`: the next read would show the value.
fn still_masked(shown: &str, text: &str) -> Result<(), Refusal> {
    let after = masked_file(text);
    let mut after = after.lines();
    for (index, line) in shown.lines().enumerate() {
        let after = after.next().unwrap_or_default();
        if line.contains(MASK) && line.trim() != after.trim() {
            return Err(Refusal::new(MASK_BACK).with_details(vec![
                format!("line {} would show it", index + 1),
                "keep the parameter's name, or write a {{variable}} for its value".to_owned(),
            ]));
        }
    }
    Ok(())
}

/// `text` with each edit applied to what an agent was shown of it, as the page applies them. Matching
/// the text itself would tell an agent whether its guess of a value is right.
pub(super) fn edited(text: &str, edits: &[McpTextEdit]) -> Result<String, Refusal> {
    let mut text = text.to_owned();
    for (index, edit) in edits.iter().enumerate() {
        let number = index + 1;
        let shown = masked_file(&text);
        let found = shown.matches(edit.old_text.as_str()).count();
        if edit.old_text.is_empty() || found == 0 {
            return Err(Refusal::new(format!("edit {number}: oldText is not in the tab"))
                .with_details(vec!["read_tab shows the text as it is now".to_owned()]));
        }
        if found > 1 {
            return Err(Refusal::new(format!("edit {number}: oldText occurs {found} times"))
                .with_details(vec!["quote more of the text around it so it occurs once".to_owned()]));
        }
        let start = shown.find(edit.old_text.as_str()).unwrap_or_default();
        let end = start + edit.old_text.len();
        let (Some(from), Some(to)) = (behind(&shown, &text, start), behind(&shown, &text, end)) else {
            return Err(Refusal::new(MASK_BACK).with_details(vec![
                format!("edit {number} is between two such values of one line"),
                "ask the user to change that line".to_owned(),
            ]));
        };
        text.replace_range(from..to, &edit.new_text);
        still_masked(&shown.replacen(edit.old_text.as_str(), &edit.new_text, 1), &text)?;
    }
    Ok(text)
}

/// Where the byte `at` of the masked text is in the text. `None` between two masked values.
fn behind(shown: &str, text: &str, at: usize) -> Option<usize> {
    let line_of = |text: &str, line: usize| {
        let start = text.split_inclusive('\n').take(line).map(str::len).sum::<usize>();
        let len = text[start..].split_inclusive('\n').next().map_or(0, str::len);
        (start, len)
    };
    let line = shown[..at].matches('\n').count();
    let ((shown_start, shown_len), (start, len)) = (line_of(shown, line), line_of(text, line));
    let (seen, real) = (&shown[shown_start..shown_start + shown_len], &text[start..start + len]);
    let (before, after) = seen.split_at(at - shown_start);
    if real.starts_with(before) {
        Some(start + before.len())
    } else {
        real.ends_with(after).then(|| start + len - after.len())
    }
}

/// The window of `line` around UTF-16 unit `at`, and where `at` is in it.
fn preview(line: &str, at: usize) -> (String, usize) {
    let units: Vec<u16> = line.encode_utf16().collect();
    let from = at.saturating_sub(PREVIEW_LEAD).min(units.len());
    let to = (from + PREVIEW_LIMIT).min(units.len());
    (String::from_utf16_lossy(&units[from..to]), at - from)
}

/// What `search` found, without a match inside a masked value: that it matched would give the value
/// away, a letter at a time. `read` gives a file's text.
pub(super) fn mask_matches(found: &mut Value, query: &str, read: impl Fn(&str) -> Option<String>) {
    let needle = query.trim().to_lowercase();
    let mut files: HashMap<String, Option<(String, String)>> = HashMap::new();
    let Some(matches) = found["matches"].as_array_mut() else {
        return;
    };
    let before = matches.len();
    matches.retain_mut(|hit| {
        let file = hit["file"].as_str().unwrap_or_default().to_owned();
        let texts = files.entry(file.clone()).or_insert_with(|| {
            read(&file).map(|text| {
                let masked = masked_file(&text);
                (text, masked)
            })
        });
        // A file that went away since cannot be checked.
        let Some((text, masked)) = texts else {
            return false;
        };
        let index = hit["line"]
            .as_u64()
            .and_then(|line| usize::try_from(line).ok())
            .map_or(0, |line| line.saturating_sub(1));
        let (line, shown) = (text.lines().nth(index), masked.lines().nth(index));
        if line == shown {
            return line.is_some();
        }
        let shown = shown.unwrap_or_default();
        let lowered = shown.to_lowercase();
        let Some(at) = lowered.find(&needle) else {
            return false;
        };
        let (text, offset) = preview(shown, lowered[..at].encode_utf16().count());
        hit["preview"] = json!(text);
        hit["offset"] = json!(offset);
        true
    });
    if matches.is_empty() && before > 0 {
        found["truncated"] = json!(false);
    }
}

/// Whether a history row matches `text` by what an agent sees of it, and not by a masked value.
pub(super) fn is_found(row: &HistoryRow, text: &str) -> bool {
    let needle = text.trim().to_lowercase();
    let has = |field: Option<&str>| field.is_some_and(|field| field.to_lowercase().contains(&needle));
    let Some(target) = row.target.as_deref() else {
        return true;
    };
    let status = row.status.as_ref().map(ToString::to_string);
    needle.is_empty()
        || has(Some(&scan(target, Shape::Url)))
        || !has(Some(target))
        || has(Some(&row.name))
        || has(status.as_deref())
        || has(row.agent.as_deref())
        || has(row.method.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_a_credential_in_a_url_when_masked_then_only_its_value_goes() {
        for (text, shown) in [
            (
                "https://a.test/x?access_token=abc&page=2#top",
                "https://a.test/x?access_token=••••••&page=2#top",
            ),
            ("wss://a.test/?page=2&apiKey=abc", "wss://a.test/?page=2&apiKey=••••••"),
            (
                "https://a.test/cb#access_token=abc&state=1",
                "https://a.test/cb#access_token=••••••&state=1",
            ),
            (
                "https://a.test/?access%5Ftoken=abc",
                "https://a.test/?access%5Ftoken=••••••",
            ),
            ("https://a.test/?token=a%26b?c&d=1", "https://a.test/?token=••••••&d=1"),
            // A url in a url, encoded once and twice.
            (
                "https://a.test/?next=https%3A%2F%2Fb%2F%3Ftoken%3Dabc%26x%3D1&y=2",
                "https://a.test/?next=https%3A%2F%2Fb%2F%3Ftoken%3D••••••%26x%3D1&y=2",
            ),
            (
                "?a=b%253Ftoken%253Dabc%2526x&y=2",
                "?a=b%253Ftoken%253D••••••%2526x&y=2",
            ),
            // In a sentence, JSON, HTML and a shell word.
            (
                "error sending request for url (https://a.test/?token=abc): refused",
                "error sending request for url (https://a.test/?token=••••••): refused",
            ),
            (
                r#"{"u":"https://a/?token=abc","n":1}"#,
                r#"{"u":"https://a/?token=••••••","n":1}"#,
            ),
            (
                r"https://a/?x=1\u0026token=abc\u0026y=2",
                r"https://a/?x=1\u0026token=••••••\u0026y=2",
            ),
            (
                r#"{\"u\":\"https://a/?token=abc\"}"#,
                r#"{\"u\":\"https://a/?token=••••••\"}"#,
            ),
            ("<a href='/?x=1&amp;token=abc'>", "<a href='/?x=1&amp;token=••••••'>"),
            (
                r"curl 'https://a/?token=ab'\''cd' -v",
                "curl 'https://a/?token=••••••' -v",
            ),
            // A space in a value, where quotes say how far the url goes.
            (
                "url \"https://a/?token=one two\" is not valid",
                "url \"https://a/?token=••••••\" is not valid",
            ),
            (
                "curl 'https://a/?token=one two&x=1' -v",
                "curl 'https://a/?token=••••••&x=1' -v",
            ),
            (
                "a \"https://a/?token=one and two",
                "a \"https://a/?token=•••••• and two",
            ),
            // Nothing to hide.
            (
                "https://a.test/?token={{token}}&page=2",
                "https://a.test/?token={{token}}&page=2",
            ),
            (
                "https://a.test/?token={{my token}}",
                "https://a.test/?token={{my token}}",
            ),
            ("https://a.test/?token=&page=2", "https://a.test/?token=&page=2"),
            ("https://a.test/token=abc?page=2", "https://a.test/token=abc?page=2"),
            ("if (a && token == b) {}", "if (a && token == b) {}"),
            ("token=abc", "token=abc"),
        ] {
            assert_eq!(masked_text(text), shown);
            assert_eq!(masked_text(shown), shown, "twice");
        }
        assert_eq!(masked_text("?token=x{{token}}"), "?token=••••••");
    }

    #[test]
    fn given_a_text_read_in_parts_when_masked_then_no_part_shows_a_piece_of_the_value() {
        let text = "see https://a.test/?access_token=ab).cd)ef&page=2 and on";
        for cut in 0..=text.len() {
            let (before, after) = text.split_at(cut);
            let shown = masked_after(before, after);
            for piece in ["ab", "cd", "ef"] {
                assert!(!shown.contains(piece), "{cut}: {shown}");
            }
            assert!(cut > text.len() - 7 || shown.ends_with(" and on"), "{cut}: {shown}");
        }
        assert_eq!(masked_after("https://a/?tok", "en=abc&x=1"), "en=••••••&x=1");
    }

    #[test]
    fn given_a_field_that_is_a_url_or_a_query_when_masked_then_a_space_does_not_end_the_value() {
        let mut answer = json!({
            "url": "https://a/?token=one two\"three&x=1",
            "words": ["curl", "https://a/?token=one two", "{\"u\":\"https://a/?token=one\",\"n\":1}"],
            "query": "access_token=abc&x=1",
            "headers": [["Location", "https://b/?token=abc"]],
            "console": [{ "text": r#"[{"key":"token","value":"a\"b"},{"key":"page","value":"2"}]"# }],
            "body": { "text": r#"[{"key":"token","value":"kept"}]"# },
        });
        mask_answer(&mut answer);
        assert_eq!(
            answer,
            json!({
                "url": "https://a/?token=••••••&x=1",
                "words": ["curl", "https://a/?token=••••••", "{\"u\":\"https://a/?token=••••••\",\"n\":1}"],
                "query": "access_token=••••••&x=1",
                "headers": [["Location", "https://b/?token=••••••"]],
                "console": [{ "text": r#"[{"key":"token","value":"••••••"},{"key":"page","value":"2"}]"# }],
                "body": { "text": r#"[{"key":"token","value":"kept"}]"# },
            })
        );
    }

    const FILE: &str = "\
$kind: http-request
url: https://a.test/?token=one two
method: GET
queryParams:
  - key: access_token
    value: abc
  - key: page
    value: \"2\"
  - key: api_token
    value: def
  - key: other_token
    value: \"{{other}}\"
auth:
  type: apikey
  credentials:
    - key: key
      value: apikey
    - key: value
      value: ghi
    - key: in
      value: query
scripts:
  - type: beforeRequest
    code: |-
      pm.sendRequest(\"https://b.test/?token=jkl\");
";

    #[test]
    fn given_a_request_file_when_masked_then_its_params_and_its_key_in_the_query_go_too() {
        let shown = masked_file(FILE);

        for value in ["one", "two", "abc", "def", "ghi", "jkl"] {
            assert!(!shown.contains(value), "{value}: {shown}");
        }
        for kept in [
            "value: \"2\"",
            "\"{{other}}\"",
            "key: access_token",
            "/?token=••••••\");",
        ] {
            assert!(shown.contains(kept), "{kept}: {shown}");
        }
        assert_eq!(shown.lines().count(), FILE.lines().count());
        assert!(parse_document(&shown, Mode::Strict).is_ok());
        // The same key in a header is one too.
        assert!(!masked_file(&FILE.replace("value: query", "value: header")).contains("ghi"));
    }

    #[test]
    fn given_params_in_other_forms_when_masked_then_their_values_go() {
        for file in [
            "queryParams:\n  token: abc\n  page: 2\n",
            "queryParams: { token: abc, page: 2 }\n",
            "queryParams: [{ key: token, value: abc }]\n",
            "queryParams:\n  token: |-\n    abc\n    abc\n  page: 2\n",
            "url: >-\n  https://a/?token=abc\n  abc\nmethod: GET\n",
            // Neither parses.
            "queryParams:\n  - key: token\n    value: abc\nname: [\n",
            "queryParams: { token: abc\nname: [\n",
        ] {
            let shown = masked_file(file);
            assert!(!shown.contains("abc") && shown.contains(MASK), "{shown}");
            assert_eq!(shown.lines().count(), file.lines().count(), "{shown}");
        }
    }

    #[test]
    fn given_a_masked_file_sent_back_when_restored_then_the_values_are_the_file_s() {
        let shown = masked_file(FILE);
        assert_eq!(restored(&shown, FILE).ok().unwrap(), FILE);

        let edited = shown
            .replace("method: GET", "method: POST")
            .replace("  - key: page\n    value: \"2\"\n", "");
        let back = restored(&edited, FILE).ok().unwrap();
        assert!(!back.contains(MASK) && back.contains("method: POST"));
        assert!(back.contains("- key: api_token\n    value: def"), "{back}");
    }

    #[test]
    fn given_a_masked_line_that_changed_when_restored_then_it_is_refused() {
        let shown = masked_file(FILE);
        for edited in [
            shown.replace("https://a.test", "https://elsewhere.test"),
            // Two values are written alike, and the line above no longer tells them apart.
            shown.replace("- key: api_token", "- key: new_token"),
        ] {
            assert!(restored(&edited, FILE).is_err(), "{edited}");
        }
        assert!(refuse_mask(&shown).is_err());
    }

    #[test]
    fn given_a_match_inside_a_masked_value_when_searched_then_it_is_not_told() {
        let hit = |line: u64, preview: &str| json!({ "file": "f", "line": line, "preview": preview, "offset": 0 });
        let found = |hit: Value, query: &str| {
            let mut found = json!({ "matches": [hit], "truncated": true });
            mask_matches(&mut found, query, |_| Some(FILE.to_owned()));
            found
        };

        assert_eq!(
            found(hit(6, "value: abc"), "ab"),
            json!({ "matches": [], "truncated": false })
        );
        assert_eq!(found(hit(2, "wo"), "two")["matches"], json!([]));
        let kept = found(hit(2, "https://a.test/?token=one two"), "A.TEST");
        assert_eq!(kept["matches"][0]["preview"], "url: \"https://a.test/?token=••••••\"");
        assert_eq!(kept["matches"][0]["offset"], 14);
        assert_eq!(
            found(hit(3, "method: GET"), "get")["matches"][0]["preview"],
            "method: GET"
        );
    }
}
