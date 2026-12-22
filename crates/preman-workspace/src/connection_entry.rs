//! One entry of `.postman/connections.yaml`: read by the schema of its kind, and an edit of it
//! spliced into the file value by value (records 069 and 137).
//!
//! A new kind adds its schema to [`schema_of`]. Everything else works on the entry's JSON shape,
//! which `preman_connection` gives each kind.

use preman_connection::{ConnectionKind, ConnectionSpec};
use preman_yaml::check::{Issue, Schema, safe_parse};
use preman_yaml::edit_in::{Step, delete_in, set_in};
use preman_yaml::emit::{self, Ctx};
use preman_yaml::parse::{Kind, Mode, Node, parse_document};
use preman_yaml::{Map, Value};

use super::js;
use super::schemas::{KAFKA_CONNECTION, SQL_CONNECTION, UNKNOWN_CONNECTION};

const KIND_KEY: &str = "kind";
const LABEL_KEY: &str = "label";

fn schema_of(kind: ConnectionKind) -> &'static Schema {
    match kind {
        ConnectionKind::Sql => &SQL_CONNECTION,
        ConnectionKind::Kafka => &KAFKA_CONNECTION,
    }
}

/// What an entry holds and its label. One without a `kind` is a database.
pub(crate) fn read(entry: &Value) -> Result<(ConnectionSpec, Option<String>), Vec<Issue>> {
    let written = entry.get(KIND_KEY).and_then(Value::as_str);
    let kind = match written {
        Some(name) => ConnectionKind::of_name(name),
        None => Some(ConnectionKind::Sql),
    };
    let entry = safe_parse(kind.map_or(&UNKNOWN_CONNECTION, schema_of), entry)?;
    let label = entry
        .get(LABEL_KEY)
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(kind) = kind else {
        let name = written.unwrap_or_default().to_owned();
        return Ok((ConnectionSpec::Unknown { name }, label));
    };
    let mut json = entry.to_json(&js::number);
    json[KIND_KEY] = kind.name().into();
    let spec = serde_json::from_value(json).map_err(|error| {
        vec![Issue {
            path: Vec::new(),
            message: error.to_string(),
        }]
    })?;
    Ok((spec, label))
}

/// The entry as a new one is written: no `kind` for a database, as every file had it before there
/// were others, and the label last.
pub(crate) fn written(spec: &ConnectionSpec, label: Option<&str>) -> Map {
    let json = serde_json::to_value(spec).unwrap_or_default();
    let mut entry = match Value::from_json(&json) {
        Value::Map(map) => map,
        _ => Map::new(),
    };
    if spec.kind() == Some(ConnectionKind::Sql) {
        entry.remove(KIND_KEY);
    }
    if let Some(label) = label {
        entry.insert(LABEL_KEY, Value::Str(label.to_owned()));
    }
    entry
}

/// `text` with the entry under `name` changed from `before` to `after`: each value that differs
/// is written in its own place and quoting style, and every other byte stays, keys preman does
/// not know among them.
pub(crate) fn splice(text: &str, name: &str, before: &Map, after: &Map) -> Result<String, String> {
    let mut edits = Vec::new();
    map_edits(&[Step::Key(name.to_owned())], before, after, &mut edits);
    edits
        .iter()
        .try_fold(text.to_owned(), |text, (path, value)| match value {
            Some(value) => set(&text, path, value),
            None => delete(&text, path),
        })
}

/// A value to write at a path, or `None` to take what is there out.
type Edit = (Vec<Step>, Option<Value>);

fn at(path: &[Step], step: Step) -> Vec<Step> {
    let mut path = path.to_vec();
    path.push(step);
    path
}

fn map_edits(path: &[Step], before: &Map, after: &Map, edits: &mut Vec<Edit>) {
    for (key, value) in after.iter() {
        let path = at(path, Step::Key(key.clone()));
        match (before.get(key), value) {
            (Some(old), new) if old == new => {}
            (Some(Value::Map(old)), Value::Map(new)) => map_edits(&path, old, new, edits),
            (Some(Value::Seq(old)), Value::Seq(new)) => list_edits(&path, old, new, edits),
            _ => edits.push((path, Some(value.clone()))),
        }
    }
    for (key, _) in before.iter().filter(|(key, _)| !after.contains_key(key)) {
        edits.push((at(path, Step::Key(key.clone())), None));
    }
}

/// A shorter list loses the items that are gone, so the comments beside the others stay beside
/// them; a longer one is written over from the top and grows at its end.
fn list_edits(path: &[Step], before: &[Value], after: &[Value], edits: &mut Vec<Edit>) {
    let gone = before.len().saturating_sub(after.len());
    let kept = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let same_end = if gone == 0 {
        0
    } else {
        let ends = before.iter().rev().zip(after.iter().rev());
        ends.take(after.len() - kept)
            .take_while(|(a, b)| a == b)
            .count()
    };
    let changed = kept..after.len() - same_end;
    for i in changed.clone() {
        if before.get(i) != Some(&after[i]) {
            edits.push((at(path, Step::Index(i)), Some(after[i].clone())));
        }
    }
    for i in (changed.end..changed.end + gone).rev() {
        edits.push((at(path, Step::Index(i)), None));
    }
}

fn child<'a>(node: &'a Node, step: &Step) -> Option<&'a Node> {
    match (step, &node.kind) {
        (Step::Key(key), _) => node.pair(key).map(|(_, value)| value),
        (Step::Index(i), Kind::Seq { items, .. }) => items.get(*i),
        (Step::Index(_), _) => None,
    }
}

fn is_flow(node: &Node) -> bool {
    matches!(
        node.kind,
        Kind::Map { flow: true, .. } | Kind::Seq { flow: true, .. }
    )
}

/// The nodes `path` goes through, the root first, as far as they exist.
fn nodes_along<'a>(root: &'a Node, path: &[Step]) -> Vec<&'a Node> {
    let mut nodes = vec![root];
    for step in path {
        match child(nodes[nodes.len() - 1], step) {
            Some(node) => nodes.push(node),
            None => break,
        }
    }
    nodes
}

fn set(text: &str, path: &[Step], value: &Value) -> Result<String, String> {
    let doc = parse_document(text, Mode::Strict)?;
    let Some(root) = &doc.root else {
        return set_in(text, path, value);
    };
    let nodes = nodes_along(root, path);
    let last = nodes[nodes.len() - 1];
    let flow = nodes.iter().position(|node| is_flow(node));
    if nodes.len() > path.len()
        && let (Kind::Scalar { style }, Value::Str(_) | Value::Bool(_)) = (&last.kind, value)
    {
        let ctx = scalar_ctx(text, last, flow.is_some());
        let written = match value {
            Value::Str(value) => emit::string(value, Some(*style), &ctx),
            other => emit::node(other, &ctx),
        };
        return Ok(over(text, last.start, last.end, &written));
    }
    if let Some(flow) = flow {
        return rewrite_flow(text, nodes[flow], &path[flow..], Some(value));
    }
    if nodes.len() == path.len() && last.is_collection() {
        return Ok(added(text, last, &path[path.len() - 1], value));
    }
    set_in(text, path, value)
}

fn delete(text: &str, path: &[Step]) -> Result<String, String> {
    let doc = parse_document(text, Mode::Strict)?;
    let nodes = doc
        .root
        .as_ref()
        .map(|root| nodes_along(root, &path[..path.len() - 1]))
        .unwrap_or_default();
    match nodes.iter().position(|node| is_flow(node)) {
        Some(flow) => rewrite_flow(text, nodes[flow], &path[flow..], None),
        None => delete_in(text, path),
    }
}

fn scalar_ctx(text: &str, node: &Node, in_flow: bool) -> Ctx {
    let indent = " ".repeat(column(text, node.start));
    if in_flow {
        Ctx::flow(&indent)
    } else {
        Ctx::block(&indent)
    }
}

fn column(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(at, |line| at - line - 1)
}

fn over(text: &str, start: usize, end: usize, written: &str) -> String {
    format!("{}{written}{}", &text[..start], &text[end..])
}

/// Writes one flow collection again with the value at `path` in it set or taken out. The splice
/// in `preman_yaml` re-prints the whole file for a flow collection, comments lost.
fn rewrite_flow(
    text: &str,
    node: &Node,
    path: &[Step],
    value: Option<&Value>,
) -> Result<String, String> {
    let mut whole = node.value.clone();
    let (last, steps) = path.split_last().ok_or("an edit needs a path")?;
    let mut target = &mut whole;
    for step in steps {
        target = match (step, target) {
            (Step::Key(key), Value::Map(map)) => map.get_mut(key),
            (Step::Index(i), Value::Seq(items)) => items.get_mut(*i),
            _ => None,
        }
        .ok_or("an edit's path must exist")?;
    }
    match (last, target, value) {
        (Step::Key(key), Value::Map(map), Some(value)) => map.insert(key.clone(), value.clone()),
        (Step::Key(key), Value::Map(map), None) => {
            map.remove(key);
        }
        (Step::Index(i), Value::Seq(items), Some(value)) if *i < items.len() => {
            items[*i] = value.clone();
        }
        (Step::Index(_), Value::Seq(items), Some(value)) => items.push(value.clone()),
        (Step::Index(i), Value::Seq(items), None) if *i < items.len() => {
            items.remove(*i);
        }
        _ => return Err("an edit's path must exist".into()),
    }
    let end = flow_end(text, node);
    Ok(over(text, node.start, end, &emit::flow(&whole)))
}

/// Just past the bracket that closes a flow collection, whose own end takes in a comment after it.
fn flow_end(text: &str, node: &Node) -> usize {
    let last = match &node.kind {
        Kind::Map { pairs, .. } => pairs
            .last()
            .map(|(key, value)| if value.end > key.end { value } else { key }),
        Kind::Seq { items, .. } => items.last(),
        _ => return node.end,
    };
    let mut at = last.map_or(node.start + 1, |last| flow_end(text, last));
    while let Some(next) = text[at..node.end].chars().next() {
        match next {
            '}' | ']' => return at + next.len_utf8(),
            '#' => at += text[at..].find('\n').unwrap_or(text.len() - at),
            _ => at += next.len_utf8(),
        }
    }
    node.end
}

/// `text` with a pair or an item on a line of its own after the last one of the block collection
/// `node`, below a comment that ends that line.
fn added(text: &str, node: &Node, step: &Step, value: &Value) -> String {
    let indent = " ".repeat(column(text, node.start));
    let one = match step {
        Step::Key(key) => {
            let mut pair = Map::new();
            pair.insert(key.clone(), value.clone());
            Value::Map(pair)
        }
        Step::Index(_) => Value::Seq(vec![value.clone()]),
    };
    let line = format!("{indent}{}", emit::node(&one, &Ctx::block(&indent)));
    let end = text[..last_end(node)].trim_end().len();
    match text[end..].find('\n') {
        Some(newline) => {
            let next = end + newline + 1;
            format!("{}{line}\n{}", &text[..next], &text[next..])
        }
        None => format!("{text}\n{line}\n"),
    }
}

/// Where the last value inside `node` ends: a block collection's own end takes in what follows it.
fn last_end(node: &Node) -> usize {
    match &node.kind {
        Kind::Map { flow: false, pairs } => pairs
            .last()
            .map_or(node.end, |(key, value)| last_end(value).max(key.end)),
        Kind::Seq { flow: false, items } => items.last().map_or(node.end, last_end),
        _ => node.end,
    }
}
