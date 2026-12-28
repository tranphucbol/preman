//! What `preman skill` prints.

use std::path::{Path, PathBuf};

use preman_skill::{Agent, Installed, Place, Removed, SKILL_NAME, Skill, State};
use serde_json::{Map, Value, json};

use super::to_json;
use crate::color::{bold, cyan, dim, green, yellow};
use crate::terminal::lined;
use crate::text::{pad_end, utf16_len};

const NOT_FOUND: &str = "agent not found here";
const NEWER_SKILL: &str = " (this preman has a newer skill)";

/// The folder paths are shown against.
#[derive(Clone, Copy)]
pub enum Base<'a> {
    Home(&'a Path),
    Project(&'a Path),
}

impl Base<'_> {
    fn shown(self, path: &Path) -> String {
        let (root, prefix) = match self {
            // `~` means nothing to a Windows shell.
            Self::Home(root) if cfg!(unix) => (root, "~/"),
            Self::Home(_) => return path.display().to_string(),
            Self::Project(root) => (root, ""),
        };
        path.strip_prefix(root).map_or_else(
            |_| path.display().to_string(),
            |rest| format!("{prefix}{}", rest.display()),
        )
    }
}

pub struct AgentRow {
    pub agent: Agent,
    pub found: bool,
    pub dir: PathBuf,
    pub state: State,
}

/// `Codex, Cursor and OpenCode`.
fn labels(agents: &[Agent]) -> String {
    let labels: Vec<&str> = agents.iter().map(|agent| agent.label()).collect();
    match labels.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => labels.concat(),
    }
}

/// A word for the state, and what else a reader needs.
fn describe(state: &State) -> (&'static str, Option<String>) {
    match state {
        State::NotInstalled => ("not installed", None),
        State::Installed => ("installed", None),
        State::Older { version } => ("older", Some(format!("from preman {version}"))),
        State::Newer { version } => ("newer", Some(format!("from preman {version}"))),
        State::Changed { files, update, .. } => {
            let update = if *update { NEWER_SKILL } else { "" };
            ("changed", Some(format!("{}{update}", files.join(", "))))
        }
        State::Foreign { files } => ("not preman's", Some(files.join(", "))),
        State::Linked { to, current: true } => {
            ("installed", Some(format!("a link to {}", to.display())))
        }
        State::Linked { to, .. } => ("a link", Some(format!("to {}", to.display()))),
        State::Blocked { path, why } => ("blocked", Some(format!("{}: {why}", path.display()))),
    }
}

fn state_json(state: &State) -> Map<String, Value> {
    let value = match state {
        State::NotInstalled => json!({ "state": "not-installed" }),
        State::Installed => json!({ "state": "installed" }),
        State::Older { version } => json!({ "state": "older", "version": version }),
        State::Newer { version } => json!({ "state": "newer", "version": version }),
        State::Changed {
            version,
            files,
            update,
        } => {
            json!({ "state": "changed", "version": version, "files": files, "update": update })
        }
        State::Foreign { files } => json!({ "state": "foreign", "files": files }),
        State::Linked { to, current } => json!({ "state": "linked", "to": to, "current": current }),
        State::Blocked { path, why } => {
            json!({ "state": "blocked", "blockedBy": path, "why": why })
        }
    };
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn paint(state: &State, word: &str) -> String {
    match state {
        State::Installed | State::Linked { current: true, .. } => green(word),
        State::NotInstalled => dim(word),
        _ => yellow(word),
    }
}

pub fn render_skill(skill: &Skill, base: Base<'_>, rows: &[AgentRow], json: bool) -> String {
    if json {
        let agents: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut agent = Map::new();
                agent.insert("agent".into(), row.agent.id().into());
                agent.insert("found".into(), row.found.into());
                agent.insert("path".into(), row.dir.to_string_lossy().into());
                agent.extend(state_json(&row.state));
                Value::Object(agent)
            })
            .collect();
        return to_json(
            &json!({ "skill": SKILL_NAME, "version": skill.version, "agents": agents }),
        );
    }
    let place = match base {
        Base::Home(_) => "your home folder".to_owned(),
        Base::Project(root) => root.display().to_string(),
    };
    let mut lines = vec![
        format!("{} {} in {place}", bold(SKILL_NAME), skill.version),
        String::new(),
    ];
    let width = |text: &dyn Fn(&AgentRow) -> usize| rows.iter().map(text).max().unwrap_or(0);
    let agents = width(&|row| utf16_len(row.agent.label()));
    let words = width(&|row| utf16_len(describe(&row.state).0));
    for row in rows {
        let (word, detail) = describe(&row.state);
        let missing = if row.found {
            String::new()
        } else {
            dim(&format!("  ({NOT_FOUND})"))
        };
        lines.push(format!(
            "  {}  {}  {}{missing}",
            pad_end(row.agent.label(), agents),
            paint(&row.state, &pad_end(word, words)),
            cyan(&base.shown(&row.dir)),
        ));
        if let Some(detail) = detail {
            lines.push(format!("  {}  {}", " ".repeat(agents), dim(&detail)));
        }
    }
    lined(&lines)
}

fn results(
    skill: &Skill,
    entries: impl Iterator<Item = (PathBuf, Vec<Agent>, Map<String, Value>)>,
) -> String {
    let results: Vec<Value> = entries
        .map(|(dir, agents, outcome)| {
            let mut entry = Map::new();
            entry.insert("path".into(), dir.to_string_lossy().into());
            let ids: Vec<&str> = agents.iter().map(|agent| agent.id()).collect();
            entry.insert("agents".into(), json!(ids));
            entry.extend(outcome);
            Value::Object(entry)
        })
        .collect();
    let report = json!({ "skill": SKILL_NAME, "version": skill.version, "results": results });
    format!("{}\n", to_json(&report))
}

fn outcome(name: &str, kept: &[String]) -> Map<String, Value> {
    Map::from_iter([
        ("outcome".to_owned(), name.into()),
        ("kept".to_owned(), json!(kept)),
    ])
}

fn refused(state: &State) -> Map<String, Value> {
    let mut entry = Map::from_iter([("outcome".to_owned(), "refused".into())]);
    entry.extend(state_json(state));
    entry
}

fn kept_line(kept: &[String]) -> String {
    if kept.is_empty() {
        return String::new();
    }
    format!(
        "  {}\n",
        dim(&format!("kept your files: {}", kept.join(", ")))
    )
}

pub fn render_installed(
    skill: &Skill,
    base: Base<'_>,
    done: &[(&Place, Installed)],
    json: bool,
) -> String {
    if json {
        return results(
            skill,
            done.iter().map(|(place, installed)| {
                let entry = match installed {
                    Installed::New { kept } => outcome("installed", kept),
                    Installed::Updated { from, kept } => {
                        let mut entry = outcome("updated", kept);
                        entry.insert("from".into(), from.as_str().into());
                        entry
                    }
                    Installed::Replaced { kept, .. } => outcome("replaced", kept),
                    Installed::Unchanged => outcome("unchanged", &[]),
                    Installed::Refused(state) => refused(state),
                };
                (place.dir.clone(), place.agents.clone(), entry)
            }),
        );
    }
    let name = format!("{} {}", bold(SKILL_NAME), skill.version);
    done.iter()
        .filter_map(|(place, installed)| {
            let agents = labels(&place.agents);
            let path = cyan(&base.shown(&place.dir));
            Some(match installed {
                Installed::New { kept } => format!(
                    "{} {name} for {agents} in {path}\n{}",
                    green("installed"),
                    kept_line(kept)
                ),
                Installed::Updated { from, kept } => format!(
                    "{} {name} for {agents} in {path} {}\n{}",
                    green("updated"),
                    dim(&format!("(was from preman {from})")),
                    kept_line(kept)
                ),
                Installed::Replaced { kept, .. } => format!(
                    "{} {name} for {agents} in {path}\n{}",
                    green("replaced"),
                    kept_line(kept)
                ),
                Installed::Unchanged => {
                    format!("{name} is already installed for {agents} in {path}\n")
                }
                Installed::Refused(_) => return None,
            })
        })
        .collect()
}

pub fn render_removed(
    skill: &Skill,
    base: Base<'_>,
    done: &[(&Place, Removed)],
    json: bool,
) -> String {
    if json {
        return results(
            skill,
            done.iter().map(|(place, removed)| {
                let entry = match removed {
                    Removed::Removed { kept } => outcome("removed", kept),
                    Removed::NotInstalled => outcome("not-installed", &[]),
                    Removed::Refused(state) => refused(state),
                };
                (place.dir.clone(), place.agents.clone(), entry)
            }),
        );
    }
    let lines: String = done
        .iter()
        .filter_map(|(place, removed)| match removed {
            Removed::Removed { kept } => Some(format!(
                "{} {} for {} from {}\n{}",
                green("removed"),
                bold(SKILL_NAME),
                labels(&place.agents),
                cyan(&base.shown(&place.dir)),
                kept_line(kept)
            )),
            _ => None,
        })
        .collect();
    let nothing = done
        .iter()
        .all(|(_, removed)| matches!(removed, Removed::NotInstalled));
    if nothing {
        return format!("{}\n", yellow("(the skill is not installed)"));
    }
    lines
}

/// Why a folder was left alone and what to do about it, for the error's details.
pub fn refusal(dir: &Path, state: &State, base: Base<'_>) -> Vec<String> {
    let dir = base.shown(dir);
    let (why, next) = match state {
        State::Changed { files, .. } => (
            format!("changed since preman wrote it: {}", files.join(", ")),
            "--force overwrites or removes these files; files you added stay".to_owned(),
        ),
        State::Foreign { files } => (
            format!("not written by preman: {}", files.join(", ")),
            "--force overwrites or removes these files; the others stay".to_owned(),
        ),
        State::Newer { version } => (
            format!("from preman {version}, which is later than this one"),
            "update preman, or go back to this version's skill with --force".to_owned(),
        ),
        State::Linked { to, .. } => (
            format!("a link to {}", to.display()),
            "--force replaces or removes the link, not what it points at".to_owned(),
        ),
        State::Blocked { path, why } => (
            format!("{} is in the way: {why}", base.shown(path)),
            "move it away first; --force does not".to_owned(),
        ),
        State::NotInstalled | State::Installed | State::Older { .. } => return Vec::new(),
    };
    vec![dir, format!("  {why}"), format!("  {next}")]
}
