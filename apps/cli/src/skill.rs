//! `preman skill`: preman's own skill in the folders coding agents read (record 147).

use std::path::{Path, PathBuf};

use preman_errors::{Exit, PremanError};
use preman_skill::{
    Agent, Installed, Machine, Place, Removed, Scope, Skill, State, inspect, install, places,
    project_root, remove,
};

use crate::args::Parsed;
use crate::cli::{VERSION, out};
use crate::render::skill::{
    AgentRow, Base, refusal, render_installed, render_removed, render_skill,
};

pub fn help() -> String {
    "preman skill — preman's own skill, for the coding agents on this machine

The skill teaches an agent to write, check and run preman's requests, flows and mocks. It is part of
preman, so it matches this version and needs no network.

Usage
  preman skill [list] [options]      what each agent has
  preman skill install [options]     install it, or update an older copy
  preman skill remove [options]      take it away; files you added stay

Options
  --agent <name>       claude, codex, cursor or opencode (repeatable)
                       (default: install, the agents found here; remove, every copy)
  --project            the repository you are in, not your home folder
  --force              also replace or remove a copy you changed, one preman did not write, or a
                       link (the link only, not what it points at)
  -d, --dir <path>     with --project, the repository (default: the current directory)
  --json               machine-readable output

Claude Code reads .claude/skills; Codex, Cursor and OpenCode share .agents/skills.

Exit codes
  0  ok        1  usage, or a copy that was left alone"
        .to_owned()
}

fn agents(values: &Parsed) -> Result<Vec<Agent>, PremanError> {
    values
        .strings("agent")
        .iter()
        .map(|name| {
            Agent::from_id(name).ok_or_else(|| {
                PremanError::new(format!("unknown agent \"{name}\""))
                    .with_details([format!("expected {}", ids(" or "))])
            })
        })
        .collect()
}

/// `claude, codex, cursor or opencode`.
fn ids(last: &str) -> String {
    let ids = Agent::ALL.map(Agent::id);
    let (end, rest) = ids.split_last().unwrap_or((&"", &[]));
    format!("{}{last}{end}", rest.join(", "))
}

struct Target {
    skill: Skill,
    machine: Machine,
    scope: Scope,
    named: Vec<Agent>,
    force: bool,
}

impl Target {
    fn read(values: &Parsed, dir: &str) -> Result<Self, PremanError> {
        let named = agents(values)?;
        let scope = if values.flag("project") {
            let dir = std::path::absolute(dir).unwrap_or_else(|_| PathBuf::from(dir));
            Scope::Project(project_root(&dir).map_err(|error| {
                error.with_details(["--project installs into a repository; name one with --dir"])
            })?)
        } else {
            Scope::Home
        };
        Ok(Self {
            skill: Skill::embedded(VERSION),
            machine: Machine::here()?,
            scope,
            named,
            force: values.flag("force"),
        })
    }

    fn base(&self) -> Base<'_> {
        match &self.scope {
            Scope::Home => Base::Home(self.machine.home()),
            Scope::Project(root) => Base::Project(root),
        }
    }

    /// Links last: one may point at a folder that this command changes first.
    fn places(&self, agents: &[Agent]) -> Vec<Place> {
        let mut places = places(&self.machine, &self.scope, agents);
        places.sort_by_key(|place| place.dir.is_symlink());
        places
    }

    fn found(&self) -> Result<Vec<Agent>, PremanError> {
        if !self.named.is_empty() {
            return Ok(self.named.clone());
        }
        let found = self.machine.found();
        if found.is_empty() {
            return Err(
                PremanError::new("no coding agent was found on this machine").with_details([
                    format!("looked for {}", Agent::ALL.map(Agent::label).join(", ")),
                    format!("name one with --agent {}", ids(" or ")),
                ]),
            );
        }
        Ok(found)
    }
}

pub fn command(
    values: &Parsed,
    dir: &str,
    rest: &[String],
    json: bool,
) -> Result<Exit, PremanError> {
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] => list(&Target::read(values, dir)?, json),
        ["install"] => install_all(&Target::read(values, dir)?, json),
        ["remove"] => remove_all(&Target::read(values, dir)?, json),
        [sub @ ("list" | "install" | "remove"), ..] => Err(PremanError::new(format!(
            "usage: preman skill {sub} [--agent <name>] [--project]"
        ))),
        [sub, ..] => Err(
            PremanError::new(format!("unknown skill subcommand \"{sub}\""))
                .with_details(["expected list, install or remove"]),
        ),
    }
}

fn list(target: &Target, json: bool) -> Result<Exit, PremanError> {
    let agents = if target.named.is_empty() {
        &Agent::ALL[..]
    } else {
        &target.named
    };
    let mut rows = Vec::new();
    for agent in agents {
        for place in places(&target.machine, &target.scope, &[*agent]) {
            rows.push(AgentRow {
                agent: *agent,
                found: target.machine.has(*agent),
                state: inspect(&target.skill, &place)?,
                dir: place.dir,
            });
        }
    }
    out(&format!(
        "{}\n",
        render_skill(&target.skill, target.base(), &rows, json)
    ));
    Ok(Exit::Ok)
}

fn install_all(target: &Target, json: bool) -> Result<Exit, PremanError> {
    let places = target.places(&target.found()?);
    let done = each(&places, |place| install(&target.skill, place, target.force));
    out(&render_installed(
        &target.skill,
        target.base(),
        &done.finished,
        json,
    ));
    done.end("installed", target.base(), |outcome| match outcome {
        Installed::Refused(state) => Some(state),
        _ => None,
    })
}

fn remove_all(target: &Target, json: bool) -> Result<Exit, PremanError> {
    let every = target.named.is_empty();
    let agents = if every {
        &Agent::ALL[..]
    } else {
        &target.named
    };
    let places = target.places(agents);
    let mut done = each(&places, |place| remove(&target.skill, place, target.force));
    if every {
        // Something in the way of a skill nobody asked about by name is no failed removal.
        done.finished
            .retain(|(_, outcome)| !matches!(outcome, Removed::Refused(State::Blocked { .. })));
    }
    out(&render_removed(
        &target.skill,
        target.base(),
        &done.finished,
        json,
    ));
    done.end("removed", target.base(), |outcome| match outcome {
        Removed::Refused(state) => Some(state),
        _ => None,
    })
}

/// What happened at each place. One that fails does not stop the others.
struct Done<'a, T> {
    finished: Vec<(&'a Place, T)>,
    failed: Vec<PremanError>,
}

fn each<T>(places: &[Place], change: impl Fn(&Place) -> Result<T, PremanError>) -> Done<'_, T> {
    let mut done = Done {
        finished: Vec::new(),
        failed: Vec::new(),
    };
    for place in places {
        match change(place) {
            Ok(outcome) => done.finished.push((place, outcome)),
            Err(error) => done.failed.push(error),
        }
    }
    done
}

impl<T> Done<'_, T> {
    /// Exit 0, or one error that names every place that was left as it was.
    fn end(
        self,
        verb: &str,
        base: Base<'_>,
        refused: impl Fn(&T) -> Option<&State>,
    ) -> Result<Exit, PremanError> {
        let left: Vec<(&Path, &State)> = self
            .finished
            .iter()
            .filter_map(|(place, outcome)| Some((place.dir.as_path(), refused(outcome)?)))
            .collect();
        let mut details: Vec<String> = left
            .iter()
            .flat_map(|(dir, state)| refusal(dir, state, base))
            .collect();
        for error in &self.failed {
            details.push(error.message.clone());
            details.extend(error.details.iter().map(|line| format!("  {line}")));
        }
        if details.is_empty() {
            return Ok(Exit::Ok);
        }
        let count = left.len() + self.failed.len();
        let where_ = if count == 1 {
            String::new()
        } else {
            format!(" in {count} folders")
        };
        Err(PremanError::new(format!("the skill was not {verb}{where_}")).with_details(details))
    }
}
