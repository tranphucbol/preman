//! `preman connections`: the workspace's saved connections, of every kind (record 137).

use preman_api::connections::{self, add, describe, edit, places, remove, rename};
use preman_api::selection::CLI_CERT_LABEL;
use preman_connection::ConnectionFields;
use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertLayer;
use preman_workspace::discover::{Workspace, require_workspace};
use preman_workspace::environments::{find_environment, list_environments};

use crate::args::Parsed;
use crate::cli::{cwd, out, tls_certs};
use crate::render::connections::{
    render_connection, render_connection_saved, render_connection_test, render_connections,
    render_name_gone,
};

pub fn help() -> String {
    "preman connections — the saved connections of .postman/connections.yaml

Usage
  preman connections [list] [options]             every connection and where it points
  preman connections show <name> [options]        one connection, its variables and requests
  preman connections test <name> [options]        connect once and say what answered
  preman connections add <name> <fields>          save a new connection
  preman connections edit <name> <fields>         change the fields given, keep the rest
  preman connections rename <name> <new name>     requests that name it are listed, not changed
  preman connections duplicate <name>             a copy beside it
  preman connections delete <name>                requests that name it are listed, not changed

Fields
  --kind <kind>            sql, kafka or redis (default: the kind the other fields belong to)
  --label <text>           a name to read; \"\" drops it
  --url <url>              sql: the database's url; redis: redis:// or rediss:// for TLS
  --brokers <host:port>    kafka: a broker, or several with commas between (repeatable)
  --tls <mode>             kafka: off, encrypt (the certificate is not checked) or verify
  --sasl <mechanism>       kafka: none, plain, scram-sha-256 or scram-sha-512
  --username <name>        kafka: the SASL username
  --password <password>    kafka: the SASL password
  --registry <url>         kafka: the schema registry; \"\" drops it

Options
  -e, --env <name>         environment the {{variables}} resolve from
                           (auto-selected if only one exists)
  -d, --dir <path>         workspace directory (default: search up from cwd)
  --ssl-extra-ca-certs <path>, --ssl-client-cert <path>, --ssl-client-key <path>,
  --ssl-client-passphrase <text>, -k, --insecure
                           with test, the TLS material, as for a run
  --json                   machine-readable output

A password is shown masked, always. connections.yaml is committed with the workspace, so give a
password as a {{variable}} and keep its value in a personal environment.

Exit codes
  0  ok        1  usage or configuration        2  the test did not connect"
        .to_owned()
}

fn usage(line: &str) -> PremanError {
    PremanError::new(format!("usage: preman connections {line}"))
}

/// The environment `--env` names, or the only one there is. One that does not exist is refused
/// here, before a command that writes has written anything.
fn environment(ws: &Workspace, values: &Parsed) -> Result<Option<String>, PremanError> {
    if let Some(name) = values.string("env") {
        if find_environment(ws, name)?.is_none() {
            return Err(PremanError::new(format!(
                "environment \"{name}\" not found"
            )));
        }
        return Ok(Some(name.to_owned()));
    }
    let mut all = list_environments(ws)?;
    Ok((all.len() == 1).then(|| all.remove(0).name))
}

fn fields(values: &Parsed) -> ConnectionFields {
    let text = |name: &str| values.string(name).map(str::to_owned);
    let brokers = values.strings("brokers");
    ConnectionFields {
        kind: text("kind"),
        url: text("url"),
        brokers: (!brokers.is_empty()).then(|| brokers.to_vec()),
        tls: text("tls"),
        sasl: text("sasl"),
        username: text("username"),
        password: text("password"),
        registry: text("registry"),
    }
}

pub fn command(
    values: &Parsed,
    dir: &str,
    rest: &[String],
    json: bool,
) -> Result<Exit, PremanError> {
    let ws = require_workspace(dir)?;
    let root = ws.root.as_str();
    let env = environment(&ws, values)?;
    let env = env.as_deref();
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let text = match words.as_slice() {
        [] | ["list"] => render_connections(&places(root, env)?, json),
        ["show", name] => render_connection(&describe(root, name, env)?, json),
        ["test", name] => return test(values, root, name, env, json),
        ["add", name] => {
            add(root, name, &fields(values), values.string("label"))?;
            render_connection_saved("added", &describe(root, name.trim(), env)?, json)
        }
        ["edit", name] => {
            edit(root, name, &fields(values), values.string("label"))?;
            render_connection_saved("changed", &describe(root, name, env)?, json)
        }
        ["rename", name, renamed] => render_name_gone(&rename(root, name, renamed, env)?, json),
        ["duplicate", name] => {
            let copy = connections::duplicate(root, name)?;
            render_connection_saved("added", &describe(root, &copy, env)?, json)
        }
        ["delete", name] => render_name_gone(&remove(root, name, env)?, json),
        ["list", ..] => return Err(usage("list")),
        ["rename", ..] => return Err(usage("rename <name> <new name>")),
        [
            sub @ ("show" | "test" | "add" | "edit" | "duplicate" | "delete"),
            ..,
        ] => {
            return Err(usage(&format!("{sub} <name>")));
        }
        [sub, ..] => {
            return Err(
                PremanError::new(format!("unknown connections subcommand \"{sub}\"")).with_details(
                    ["expected list, show, test, add, edit, rename, duplicate or delete"],
                ),
            );
        }
    };
    out(&format!("{text}\n"));
    Ok(Exit::Ok)
}

fn test(
    values: &Parsed,
    root: &str,
    name: &str,
    env: Option<&str>,
    json: bool,
) -> Result<Exit, PremanError> {
    let saved = connections::read(root, name, env)?;
    let certs = TlsCertLayer {
        label: CLI_CERT_LABEL.to_owned(),
        base_dir: cwd(),
        input: tls_certs(values),
    };
    let answer = connections::test(root, &saved.spec, env, Some(certs))?;
    out(&format!(
        "{}\n",
        render_connection_test(&saved.name, &answer, json)
    ));
    Ok(if answer.ok { Exit::Ok } else { Exit::Transport })
}
