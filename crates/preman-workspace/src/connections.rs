//! `.postman/connections.yaml`: the databases, Kafka clusters and Redis servers a workspace's
//! requests name (records 131, 137 and 138).
//!
//! A request names a connection instead of holding its address and login, so the `{{vars}}` in
//! them (a password in a personal environment, say) are written once and the committed request
//! carries no host.

use std::fs::File;

use preman_connection::{
    ConnectionKind, ConnectionSpec, KafkaConnection, RedisConnection, SqlConnection,
};
use preman_errors::PremanError;
use preman_yaml::check::{Issue, safe_parse};
use preman_yaml::edit_in::{Step, delete_in, rename_key_in};
use preman_yaml::emit::stringify;
use preman_yaml::parse::{Mode, parse};
use preman_yaml::{Map, Value};

use super::atomic::write_file_atomic;
use super::connection_entry;
use super::discover::{ROOT_PATH, or_empty};
use super::path;
use super::paths::DOT_POSTMAN_DIR;
use super::schemas::CONNECTIONS_FILE;
use super::splice::{checked, splice, with_line_endings_of};
use super::text::{exists, read_utf8};

pub const CONNECTIONS_FILE_NAME: &str = "connections.yaml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub label: Option<String>,
    /// What it reaches and how, as written: `{{vars}}` unresolved.
    pub spec: ConnectionSpec,
}

/// The connections in file order, and the directory a relative `sqlite:` path resolves against:
/// the workspace root, where `postman/` and `.postman/` sit, so `sqlite:shop.db` is beside them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Connections {
    pub list: Vec<Connection>,
    pub base_dir: String,
}

impl Connections {
    /// The connection called `name`, of any kind, for one who manages connections; an unknown name
    /// lists the ones there are.
    pub fn named(&self, name: &str) -> Result<&Connection, PremanError> {
        self.find(name)
            .ok_or_else(|| not_found(name).with_details([self.known(None)]))
    }

    /// The database a SQL request names.
    pub fn sql(&self, name: &str) -> Result<&SqlConnection, PremanError> {
        self.of_kind(name, ConnectionKind::Sql, ConnectionSpec::as_sql)
    }

    /// The cluster a Kafka request names.
    pub fn kafka(&self, name: &str) -> Result<&KafkaConnection, PremanError> {
        self.of_kind(name, ConnectionKind::Kafka, ConnectionSpec::as_kafka)
    }

    /// The server a Redis request names.
    pub fn redis(&self, name: &str) -> Result<&RedisConnection, PremanError> {
        self.of_kind(name, ConnectionKind::Redis, ConnectionSpec::as_redis)
    }

    fn find(&self, name: &str) -> Option<&Connection> {
        self.list.iter().find(|c| c.name == name)
    }

    fn of_kind<'a, T>(
        &'a self,
        name: &str,
        kind: ConnectionKind,
        typed: impl Fn(&'a ConnectionSpec) -> Option<&'a T>,
    ) -> Result<&'a T, PremanError> {
        let Some(connection) = self.find(name) else {
            return Err(not_found(name).with_details([
                self.known(Some(kind)),
                format!(
                    "add it to {DOT_POSTMAN_DIR}/{CONNECTIONS_FILE_NAME} with {}",
                    kind.needs()
                ),
            ]));
        };
        typed(&connection.spec).ok_or_else(|| {
            PremanError::new(format!(
                "\"{name}\" is a {} connection, not a {} one",
                connection.spec.kind_label(),
                kind.label()
            ))
            .with_details([self.known(Some(kind))])
        })
    }

    /// `only` limits the names listed to one kind.
    fn known(&self, only: Option<ConnectionKind>) -> String {
        let names: Vec<&str> = self
            .list
            .iter()
            .filter(|c| only.is_none() || c.spec.kind() == only)
            .map(|c| c.name.as_str())
            .collect();
        match (names.is_empty(), only) {
            (false, _) => format!("connections: {}", names.join(", ")),
            (true, Some(kind)) if !self.list.is_empty() => format!(
                "{DOT_POSTMAN_DIR}/{CONNECTIONS_FILE_NAME} defines no {} connections",
                kind.label()
            ),
            (true, _) => {
                format!("{DOT_POSTMAN_DIR}/{CONNECTIONS_FILE_NAME} defines no connections")
            }
        }
    }
}

pub fn connections_path(root: &str) -> String {
    path::join(&[root, DOT_POSTMAN_DIR, CONNECTIONS_FILE_NAME])
}

/// Reads `.postman/connections.yaml`; a workspace without one has no connections.
/// `root` is the workspace root, the directory holding `.postman/`.
pub fn load_connections(root: &str) -> Result<Connections, PremanError> {
    let file = connections_path(root);
    let base_dir = root.to_owned();
    if !exists(&file) {
        return Ok(Connections {
            list: Vec::new(),
            base_dir,
        });
    }
    let raw = read_utf8(&file)
        .and_then(|text| parse(&text, Mode::Strict))
        .map_err(|message| PremanError::new(format!("failed to parse {file}: {message}")))?;
    let unexpected = |issues: Vec<Issue>| {
        PremanError::new(format!("unexpected shape in {file}"))
            .with_details(issues.iter().map(|i| i.line(ROOT_PATH)))
    };
    let data = safe_parse(&CONNECTIONS_FILE, &or_empty(raw)).map_err(unexpected)?;
    let mut list = Vec::new();
    let mut issues = Vec::new();
    for (name, entry) in data.as_map().into_iter().flat_map(Map::iter) {
        match connection_entry::read(entry) {
            Ok((spec, label)) => list.push(Connection {
                name: name.clone(),
                label,
                spec,
            }),
            Err(found) => issues.extend(found.into_iter().map(|mut issue| {
                issue.path.insert(0, name.clone());
                issue
            })),
        }
    }
    if issues.is_empty() {
        Ok(Connections { list, base_dir })
    } else {
        Err(unexpected(issues))
    }
}

fn not_found(name: &str) -> PremanError {
    PremanError::new(format!("no connection named \"{name}\""))
}

const COPY_SUFFIX: &str = "_copy";
const FIRST_NUMBERED_COPY: u32 = 2;
const COPY_LIMIT: u32 = 100;
/// What a request writes around a variable; a connection named with one could never be told
/// from a variable that names it.
const TOKEN_BRACES: [&str; 2] = ["{{", "}}"];

/// Creates a connection (`previous` is `None`) or saves an existing one under `previous`, renamed
/// when `connection.name` differs. A saved connection keeps its kind: the requests that name it
/// are of that kind. Only the values that changed are spliced, so every other byte of
/// `.postman/connections.yaml` stays as it was (record 069).
pub fn save_connection(
    root: &str,
    previous: Option<&str>,
    connection: &Connection,
) -> Result<(), PremanError> {
    let _turn = writer_turn(root);
    save_in_turn(root, previous, connection)
}

/// Saves what `change` makes of the connection `name`, read in the same turn as it is written: two
/// changes of different fields at once both stay.
pub fn change_connection(
    root: &str,
    name: &str,
    change: impl FnOnce(&Connection) -> Result<Connection, PremanError>,
) -> Result<(), PremanError> {
    let _turn = writer_turn(root);
    let changed = change(load_connections(root)?.named(name)?)?;
    save_in_turn(root, Some(name), &changed)
}

fn save_in_turn(
    root: &str,
    previous: Option<&str>,
    connection: &Connection,
) -> Result<(), PremanError> {
    let name = checked_name(&connection.name)?;
    connection.spec.check()?;
    let existing = load_connections(root)?;
    let file = connections_path(root);
    let mut text = current_text(&file)?;
    let taken = |n: &str| existing.list.iter().any(|c| c.name == n);
    let before = match previous {
        Some(previous) => {
            let found = existing.named(previous)?.clone();
            if found.spec.kind() != connection.spec.kind() {
                return Err(other_kind(&found, &connection.spec));
            }
            if previous != name {
                if taken(name) {
                    return Err(already_exists(name));
                }
                let renamed = edit(&file, rename_key_in(&text, &[key(previous)], name))?;
                let wanted = document(&file, &text)?
                    .iter()
                    .map(|(k, entry)| {
                        let k = if k == previous { name } else { k.as_str() };
                        (k.to_owned(), entry.clone())
                    })
                    .collect();
                text = edit(&file, checked(&text, &renamed, &Value::Map(wanted)))?;
            }
            Some(found)
        }
        None => {
            if taken(name) {
                return Err(already_exists(name));
            }
            None
        }
    };
    let label = connection.label.as_deref().filter(|l| !l.trim().is_empty());
    let after = connection_entry::written(&connection.spec, label);
    let written = match before {
        Some(before) => {
            let before = connection_entry::written(&before.spec, before.label.as_deref());
            edit(&file, splice(&text, &[key(name)], &before, &after))?
        }
        None => {
            let mut wanted = document(&file, &text)?;
            wanted.insert(name, Value::Map(after.clone()));
            let written = appended(&text, name, after);
            edit(&file, checked(&text, &written, &Value::Map(wanted)))?
        }
    };
    write_file_atomic(&file, &written)
}

/// `text` with a new entry after its last line, every byte before it kept: the splice would carry
/// a comment on the last line down to the new entry's.
fn appended(text: &str, name: &str, entry: Map) -> String {
    let mut document = Map::new();
    document.insert(name, Value::Map(entry));
    let block = stringify(&Value::Map(document));
    if text.trim().is_empty() {
        return block;
    }
    let separator = if text.ends_with('\n') { "" } else { "\n" };
    format!("{text}{separator}{block}")
}

/// Copies `name` to the first free `<name>_copy`, `<name>_copy_2`, ... at the end of the file, and
/// returns the new name.
pub fn duplicate_connection(root: &str, name: &str) -> Result<String, PremanError> {
    let _turn = writer_turn(root);
    let existing = load_connections(root)?;
    let source = existing.named(name)?.clone();
    let taken = |n: &str| existing.list.iter().any(|c| c.name == n);
    let mut copy = format!("{name}{COPY_SUFFIX}");
    let mut n = FIRST_NUMBERED_COPY;
    while taken(&copy) {
        if n > COPY_LIMIT {
            return Err(PremanError::new(format!(
                "cannot find a free name for a copy of connection \"{name}\""
            ))
            .with_details([format!("tried up to \"{name}{COPY_SUFFIX}_{COPY_LIMIT}\"")]));
        }
        copy = format!("{name}{COPY_SUFFIX}_{n}");
        n += 1;
    }
    save_in_turn(
        root,
        None,
        &Connection {
            name: copy.clone(),
            ..source
        },
    )?;
    Ok(copy)
}

/// Waits until no other preman, window or CLI, is between reading and writing the connections of
/// `root`; the turn ends when the answer is dropped, or its process dies. A disk that cannot lock
/// gives none, and the write goes ahead as it would have without one.
fn writer_turn(root: &str) -> Option<File> {
    let held = lock_file(root).ok()?;
    held.lock().ok()?;
    Some(held)
}

/// The workspace directory itself is what is locked, so nothing is left in the workspace.
#[cfg(not(windows))]
fn lock_file(root: &str) -> std::io::Result<File> {
    File::open(root)
}

/// Windows locks files only, so an empty one in the user's temp directory stands for `root`.
#[cfg(windows)]
fn lock_file(root: &str) -> std::io::Result<File> {
    use sha2::{Digest, Sha256};

    let real = std::fs::canonicalize(root)?;
    let digest = Sha256::digest(real.to_string_lossy().as_bytes());
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(std::env::temp_dir().join(format!("preman-{name}.lock")))
}

/// Takes `name` out of `.postman/connections.yaml`, the rest of the file as it was.
pub fn delete_connection(root: &str, name: &str) -> Result<(), PremanError> {
    let _turn = writer_turn(root);
    let existing = load_connections(root)?;
    existing.named(name)?;
    let file = connections_path(root);
    let text = current_text(&file)?;
    let written = if existing.list.len() == 1 {
        // The splice cannot take a map's last key; the comments above the map are what is left.
        with_line_endings_of(&text, &leading_comments(&text))
    } else {
        let mut wanted = document(&file, &text)?;
        wanted.remove(name);
        let written = edit(&file, delete_in(&text, &[key(name)]))?;
        edit(&file, checked(&text, &written, &Value::Map(wanted)))?
    };
    write_file_atomic(&file, &written)
}

fn key(name: &str) -> Step {
    Step::Key(name.to_owned())
}

fn current_text(file: &str) -> Result<String, PremanError> {
    if !exists(file) {
        return Ok(String::new());
    }
    read_utf8(file).map_err(|message| PremanError::new(format!("failed to read {file}: {message}")))
}

/// The entries of the file's `text`, none for an empty one.
fn document(file: &str, text: &str) -> Result<Map, PremanError> {
    match or_empty(edit(file, parse(text, Mode::Strict))?) {
        Value::Map(entries) => Ok(entries),
        _ => Ok(Map::new()),
    }
}

fn edit<T>(file: &str, result: Result<T, String>) -> Result<T, PremanError> {
    result.map_err(|message| PremanError::new(format!("failed to edit {file}: {message}")))
}

fn leading_comments(text: &str) -> String {
    let mut lines: Vec<&str> = text
        .lines()
        .take_while(|line| line.trim_start().starts_with('#') || line.trim().is_empty())
        .collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn already_exists(name: &str) -> PremanError {
    PremanError::new(format!("a connection named \"{name}\" already exists"))
        .with_details(["pick another name, or edit the one there is"])
}

fn other_kind(saved: &Connection, spec: &ConnectionSpec) -> PremanError {
    PremanError::new(format!(
        "\"{}\" is a {} connection and cannot become a {} one",
        saved.name,
        saved.spec.kind_label(),
        spec.kind_label()
    ))
    .with_details(["add a new connection, and name it in the requests that should use it"])
}

/// The name as a request will write it: trimmed, not empty, no `{{ }}`, on one line.
fn checked_name(name: &str) -> Result<&str, PremanError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(PremanError::new("a connection needs a name")
            .with_details(["requests name it in their connection field"]));
    }
    if TOKEN_BRACES.iter().any(|brace| trimmed.contains(brace)) || trimmed.contains('\n') {
        return Err(
            PremanError::new(format!("\"{trimmed}\" cannot name a connection"))
                .with_details(["a name has no {{ }} and fits on one line"]),
        );
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(text: Option<&str>) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        std::fs::create_dir_all(dir.path().join(DOT_POSTMAN_DIR)).unwrap();
        if let Some(text) = text {
            std::fs::write(
                dir.path().join(DOT_POSTMAN_DIR).join(CONNECTIONS_FILE_NAME),
                text,
            )
            .unwrap();
        }
        (dir, root)
    }

    #[test]
    fn given_connections_file_when_loaded_then_entries_keep_file_order() {
        let (_dir, ws) = workspace(Some(
            "orders:\n  url: \"mysql://app:{{pw}}@db:3306/orders\"\n  label: Orders\nlocal:\n  url: sqlite:./shop.sqlite\n",
        ));
        let connections = load_connections(&ws).unwrap();
        let names: Vec<_> = connections.list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["orders", "local"]);
        assert_eq!(
            connections.list[0].spec.as_sql().unwrap().url,
            "mysql://app:{{pw}}@db:3306/orders"
        );
        assert_eq!(connections.list[0].label.as_deref(), Some("Orders"));
    }

    #[test]
    fn given_unknown_connection_when_run_then_details_list_names() {
        let (_dir, ws) = workspace(Some(
            "orders:\n  url: sqlite:a\nbilling:\n  url: sqlite:b\n",
        ));
        let err = load_connections(&ws).unwrap().named("ledger").unwrap_err();
        assert_eq!(err.message, "no connection named \"ledger\"");
        assert_eq!(err.details[0], "connections: orders, billing");
    }

    #[test]
    fn given_no_connections_file_when_named_then_error_says_none_are_defined() {
        let (_dir, ws) = workspace(None);
        let err = load_connections(&ws).unwrap().named("orders").unwrap_err();
        assert_eq!(
            err.details[0],
            ".postman/connections.yaml defines no connections"
        );
    }

    const COMMENTED: &str = "# The databases.\norders_db:\n  # QC\n  url: \"mysql://app:{{ordersPw}}@orders-qc:3306/orders\"\n  label: Orders\n\nshop:\n  url: sqlite:shop.db   # beside postman/\n";

    fn read(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join(DOT_POSTMAN_DIR).join(CONNECTIONS_FILE_NAME))
            .unwrap()
    }

    fn connection(name: &str, url: &str, label: Option<&str>) -> Connection {
        Connection {
            name: name.into(),
            label: label.map(str::to_owned),
            spec: ConnectionSpec::sql(url),
        }
    }

    #[test]
    fn given_no_connections_file_when_one_is_created_then_the_file_holds_it() {
        let (dir, ws) = workspace(None);
        save_connection(
            &ws,
            None,
            &connection("orders_db", "mysql://app:{{ordersPw}}@h:3306/orders", None),
        )
        .unwrap();
        assert_eq!(
            read(&dir),
            "orders_db:\n  url: mysql://app:{{ordersPw}}@h:3306/orders\n"
        );
        assert_eq!(
            load_connections(&ws).unwrap().list[0]
                .spec
                .as_sql()
                .unwrap()
                .url,
            "mysql://app:{{ordersPw}}@h:3306/orders"
        );
    }

    #[test]
    fn given_a_commented_file_when_a_connection_is_created_then_it_is_appended_and_the_rest_kept() {
        let (dir, ws) = workspace(Some(COMMENTED));
        save_connection(
            &ws,
            None,
            &connection("ledger", "postgres://h:5432/ledger", Some("Ledger")),
        )
        .unwrap();
        assert_eq!(
            read(&dir),
            format!("{COMMENTED}ledger:\n  url: postgres://h:5432/ledger\n  label: Ledger\n")
        );
    }

    #[test]
    fn given_an_edited_url_when_saved_then_only_that_value_changes() {
        let (dir, ws) = workspace(Some(COMMENTED));
        save_connection(
            &ws,
            Some("orders_db"),
            &connection(
                "orders_db",
                "mysql://app:{{ordersPw}}@orders-qc:3307/orders",
                Some("Orders"),
            ),
        )
        .unwrap();
        assert_eq!(read(&dir), COMMENTED.replace(":3306/", ":3307/"));
    }

    #[test]
    fn given_a_cleared_label_when_saved_then_the_label_line_goes_and_the_rest_stays() {
        let (dir, ws) = workspace(Some(COMMENTED));
        save_connection(
            &ws,
            Some("orders_db"),
            &connection(
                "orders_db",
                "mysql://app:{{ordersPw}}@orders-qc:3306/orders",
                None,
            ),
        )
        .unwrap();
        assert_eq!(read(&dir), COMMENTED.replace("  label: Orders\n", ""));
    }

    #[test]
    fn given_a_new_name_when_saved_then_the_key_is_renamed_in_place() {
        let (dir, ws) = workspace(Some(COMMENTED));
        save_connection(
            &ws,
            Some("orders_db"),
            &connection(
                "orders",
                "mysql://app:{{ordersPw}}@orders-qc:3306/orders",
                Some("Orders"),
            ),
        )
        .unwrap();
        assert_eq!(read(&dir), COMMENTED.replace("orders_db:", "orders:"));
    }

    #[test]
    fn given_a_taken_name_when_saved_then_error_and_file_unchanged() {
        let (dir, ws) = workspace(Some(COMMENTED));
        let err = save_connection(
            &ws,
            Some("orders_db"),
            &connection("shop", "sqlite:a", None),
        )
        .unwrap_err();
        assert_eq!(err.message, "a connection named \"shop\" already exists");
        assert_eq!(read(&dir), COMMENTED);
    }

    #[test]
    fn given_a_name_with_braces_when_saved_then_error() {
        let (_dir, ws) = workspace(None);
        let err = save_connection(&ws, None, &connection("{{db}}", "sqlite:a", None)).unwrap_err();
        assert_eq!(err.message, "\"{{db}}\" cannot name a connection");
        let err = save_connection(&ws, None, &connection("  ", "sqlite:a", None)).unwrap_err();
        assert_eq!(err.message, "a connection needs a name");
    }

    #[test]
    fn given_a_connection_when_duplicated_then_the_copy_is_appended_under_a_free_name() {
        let (dir, ws) = workspace(Some(COMMENTED));
        assert_eq!(duplicate_connection(&ws, "shop").unwrap(), "shop_copy");
        assert_eq!(duplicate_connection(&ws, "shop").unwrap(), "shop_copy_2");
        assert_eq!(
            read(&dir),
            format!(
                "{COMMENTED}shop_copy:\n  url: sqlite:shop.db\nshop_copy_2:\n  url: sqlite:shop.db\n"
            )
        );
    }

    #[test]
    fn given_a_connection_when_deleted_then_its_block_goes_and_the_rest_stays() {
        let (dir, ws) = workspace(Some(COMMENTED));
        delete_connection(&ws, "shop").unwrap();
        let names: Vec<_> = load_connections(&ws)
            .unwrap()
            .list
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["orders_db"]);
        assert!(read(&dir).starts_with("# The databases.\norders_db:\n  # QC\n"));
    }

    #[test]
    fn given_the_last_connection_when_deleted_then_the_leading_comments_remain() {
        let (dir, ws) = workspace(Some("# The databases.\nshop:\n  url: sqlite:shop.db\n"));
        delete_connection(&ws, "shop").unwrap();
        assert_eq!(read(&dir), "# The databases.\n");
        assert!(load_connections(&ws).unwrap().list.is_empty());
    }

    #[test]
    fn given_an_unknown_connection_when_deleted_then_error_lists_names() {
        let (_dir, ws) = workspace(Some(COMMENTED));
        let err = delete_connection(&ws, "ledger").unwrap_err();
        assert_eq!(err.details[0], "connections: orders_db, shop");
    }

    #[test]
    fn given_a_plain_url_when_replaced_by_a_token_then_it_is_quoted_to_stay_a_string() {
        let (dir, ws) = workspace(Some("shop:\n  url: sqlite:shop.db\n"));
        save_connection(&ws, Some("shop"), &connection("shop", "{{shopUrl}}", None)).unwrap();
        assert_eq!(
            load_connections(&ws).unwrap().list[0]
                .spec
                .as_sql()
                .unwrap()
                .url,
            "{{shopUrl}}"
        );
        assert!(read(&dir).contains("url: "), "{}", read(&dir));
    }

    #[test]
    fn given_connection_without_url_when_loaded_then_shape_error() {
        let (_dir, ws) = workspace(Some("orders:\n  label: x\n"));
        let err = load_connections(&ws).unwrap_err();
        assert!(err.message.starts_with("unexpected shape in"));
    }
}
