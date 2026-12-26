//! The skill's row in an agent's tab (record 147): what it says and what its buttons do, from the
//! view the shell answers. Codex, Cursor and OpenCode share one copy, and the row says so.

use protocol::skill::{SkillCopy, SkillState, SkillView};

use crate::model::mcp::Client;

pub const INSTALLED: &str = "Skill installed";
const ABOUT: &str = "Teaches the agent to write and update preman requests. Works with the server off.";
const UPDATE_FAILED: &str = "The last update failed.";

/// The id the shell and `preman skill --agent` know the agent by.
pub fn agent_id(client: Client) -> &'static str {
    match client {
        Client::ClaudeCode => "claude",
        other => other.id(),
    }
}

/// What stands first in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    Install,
    Update,
    Installed,
}

/// Asked before a copy that is the reader's is replaced or removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub title: &'static str,
    pub body: String,
    pub submit: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRow {
    pub lead: Lead,
    pub text: String,
    /// Whether there is a copy to remove.
    pub removable: bool,
    pub ask_update: Option<Question>,
    pub ask_remove: Option<Question>,
    /// Every agent the buttons act for, for their accessible names.
    pub agents: String,
}

fn copy_of(view: &SkillView, client: Client) -> Option<&SkillCopy> {
    view.copies
        .iter()
        .find(|copy| copy.agents.iter().any(|agent| agent.id == agent_id(client)))
}

fn update_waits(copy: &SkillCopy) -> bool {
    copy.state == SkillState::Changed { update: true }
}

/// The first agent whose copy waits for the reader's word before it is updated.
pub fn waiting(view: &SkillView) -> Option<Client> {
    Client::ALL
        .into_iter()
        .find(|client| copy_of(view, *client).is_some_and(update_waits))
}

/// `OpenCode, Cursor and Codex`.
fn names(clients: &[Client]) -> String {
    let labels: Vec<&str> = clients.iter().map(|client| client.label()).collect();
    match labels.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => labels.concat(),
    }
}

/// A line of an error, as a sentence of its own.
fn sentence(text: &str) -> String {
    let mut letters = text.trim_end_matches('.').chars();
    letters
        .next()
        .map(|first| format!("{}{}.", first.to_uppercase(), letters.as_str()))
        .unwrap_or_default()
}

pub fn skill_row(view: &SkillView, client: Client) -> Option<SkillRow> {
    let copy = copy_of(view, client)?;
    let readers: Vec<Client> = Client::ALL
        .into_iter()
        .filter(|each| copy.agents.iter().any(|agent| agent.id == agent_id(*each)))
        .collect();
    let others: Vec<Client> = readers.iter().copied().filter(|each| *each != client).collect();
    let shared = !others.is_empty();
    let agents = names(&readers);
    let found = copy
        .agents
        .iter()
        .any(|agent| agent.id == agent_id(client) && agent.found);
    let this_copy = if shared { "It" } else { "This copy" };
    let for_all = if shared {
        format!(" for {agents}")
    } else {
        String::new()
    };
    let folder = &copy.folder;
    let changed = |act: &str| format!("{folder} was changed outside preman. {act} it{for_all} deletes those changes.");

    let lead = match &copy.state {
        SkillState::Missing | SkillState::Blocked { .. } => Lead::Install,
        SkillState::Outdated | SkillState::Changed { update: true } => Lead::Update,
        SkillState::Installed | SkillState::Changed { update: false } | SkillState::Linked { .. } => Lead::Installed,
    };
    let note = match &copy.state {
        SkillState::Missing if !found => Some(format!("{} was not found on this computer.", client.label())),
        SkillState::Missing | SkillState::Installed | SkillState::Outdated => None,
        SkillState::Changed { .. } => Some(format!("{this_copy} was changed outside preman.")),
        SkillState::Linked { to } => Some(format!("{this_copy} is a link to {to}.")),
        SkillState::Blocked { reason } => Some(format!("It cannot be installed. {}", sentence(reason))),
    };
    let mut text = Vec::new();
    if lead == Lead::Install && note.is_none() && copy.failed.is_empty() {
        text.push(ABOUT.to_owned());
    }
    if shared {
        text.push(format!("{} use the same copy.", names(&others)));
    }
    text.extend(note);
    if !copy.failed.is_empty() {
        text.push(UPDATE_FAILED.to_owned());
        text.extend(copy.failed.iter().map(|line| sentence(line)));
    }

    let ask_update = (copy.state == SkillState::Changed { update: true }).then(|| Question {
        title: "Replace this copy?",
        body: changed("Updating"),
        submit: "Replace",
    });
    let ask_remove = match &copy.state {
        SkillState::Changed { .. } => Some(Question {
            title: "Remove this copy?",
            body: changed("Removing"),
            submit: "Remove",
        }),
        SkillState::Linked { to } => Some(Question {
            title: "Remove this link?",
            body: format!("{folder} is a link to {to}. Removing it{for_all} leaves the files there."),
            submit: "Remove",
        }),
        _ => None,
    };
    Some(SkillRow {
        lead,
        text: text.join(" "),
        removable: lead != Lead::Install,
        ask_update,
        ask_remove,
        agents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::skill::SkillAgent;

    const CLAUDE_FOLDER: &str = "~/.claude/skills/preman-collection";
    const SHARED_FOLDER: &str = "~/.agents/skills/preman-collection";

    fn agent(id: &str) -> SkillAgent {
        SkillAgent {
            id: id.to_owned(),
            found: id != "cursor",
        }
    }

    fn view(claude: SkillState, shared: SkillState) -> SkillView {
        SkillView {
            copies: vec![
                SkillCopy {
                    agents: vec![agent("claude")],
                    folder: CLAUDE_FOLDER.to_owned(),
                    state: claude,
                    failed: Vec::new(),
                },
                SkillCopy {
                    agents: vec![agent("codex"), agent("cursor"), agent("opencode")],
                    folder: SHARED_FOLDER.to_owned(),
                    state: shared,
                    failed: Vec::new(),
                },
            ],
        }
    }

    fn row(state: &SkillState, client: Client) -> SkillRow {
        skill_row(&view(state.clone(), state.clone()), client).expect("a row")
    }

    #[test]
    fn given_no_copy_when_shown_then_the_row_installs_and_says_what_the_skill_does() {
        let claude = row(&SkillState::Missing, Client::ClaudeCode);
        assert_eq!(claude.lead, Lead::Install);
        assert_eq!(claude.text, ABOUT);
        assert!(!claude.removable);
        assert_eq!(claude.agents, "Claude Code");

        let codex = row(&SkillState::Missing, Client::Codex);
        assert_eq!(codex.text, format!("{ABOUT} OpenCode and Cursor use the same copy."));
        assert_eq!(codex.agents, "OpenCode, Cursor and Codex");
    }

    #[test]
    fn given_an_agent_that_is_not_here_when_shown_then_the_row_says_so_and_still_installs() {
        let cursor = row(&SkillState::Missing, Client::Cursor);
        assert_eq!(cursor.lead, Lead::Install);
        assert_eq!(
            cursor.text,
            "OpenCode and Codex use the same copy. Cursor was not found on this computer."
        );
    }

    #[test]
    fn given_an_installed_copy_when_shown_then_it_is_removed_without_a_question() {
        let claude = row(&SkillState::Installed, Client::ClaudeCode);
        assert_eq!((claude.lead, claude.text.as_str()), (Lead::Installed, ""));
        assert!(claude.removable);
        assert_eq!(claude.ask_remove, None);
        assert_eq!(
            row(&SkillState::Installed, Client::OpenCode).text,
            "Cursor and Codex use the same copy."
        );
    }

    #[test]
    fn given_a_changed_copy_with_an_update_when_shown_then_both_actions_ask_and_name_the_folder() {
        let state = SkillState::Changed { update: true };
        let claude = row(&state, Client::ClaudeCode);
        assert_eq!(claude.lead, Lead::Update);
        assert_eq!(claude.text, "This copy was changed outside preman.");
        assert_eq!(
            claude.ask_update.expect("a question").body,
            format!("{CLAUDE_FOLDER} was changed outside preman. Updating it deletes those changes.")
        );

        let codex = row(&state, Client::Codex);
        assert_eq!(
            codex.text,
            "OpenCode and Cursor use the same copy. It was changed outside preman."
        );
        assert_eq!(
            codex.ask_remove.expect("a question").body,
            format!(
                "{SHARED_FOLDER} was changed outside preman. Removing it for OpenCode, Cursor and Codex deletes those changes."
            )
        );
    }

    #[test]
    fn given_a_changed_copy_without_an_update_when_shown_then_only_removing_asks() {
        let claude = row(&SkillState::Changed { update: false }, Client::ClaudeCode);
        assert_eq!(claude.lead, Lead::Installed);
        assert_eq!(claude.ask_update, None);
        assert!(claude.ask_remove.is_some());
    }

    fn failed_row(state: &SkillState, lines: &[&str]) -> SkillRow {
        let mut view = view(state.clone(), SkillState::Missing);
        view.copies[0].failed = lines.iter().map(|line| (*line).to_owned()).collect();
        assert_eq!(waiting(&view), None);
        skill_row(&view, Client::ClaudeCode).expect("a row")
    }

    #[test]
    fn given_an_update_that_failed_when_shown_then_the_row_says_why_and_tries_again_unasked() {
        let claude = failed_row(
            &SkillState::Outdated,
            &["cannot change ~/skills", "Permission denied (os error 13)"],
        );
        assert_eq!(claude.lead, Lead::Update);
        assert_eq!(
            claude.text,
            "The last update failed. Cannot change ~/skills. Permission denied (os error 13)."
        );
        assert_eq!(claude.ask_update, None);
    }

    #[test]
    fn given_a_failed_update_beside_any_state_when_shown_then_the_row_still_says_why() {
        let installed = failed_row(&SkillState::Installed, &["only it has: mine.md"]);
        assert_eq!(installed.lead, Lead::Installed);
        assert_eq!(installed.text, "The last update failed. Only it has: mine.md.");

        let changed = failed_row(&SkillState::Changed { update: false }, &["only it has: mine.md"]);
        assert_eq!(
            changed.text,
            "This copy was changed outside preman. The last update failed. Only it has: mine.md."
        );

        let missing = failed_row(&SkillState::Missing, &["denied"]);
        assert_eq!(missing.lead, Lead::Install);
        assert_eq!(missing.text, "The last update failed. Denied.");
    }

    #[test]
    fn given_a_link_when_shown_then_removing_it_says_what_stays() {
        let linked = SkillState::Linked {
            to: "~/dotfiles/skill".to_owned(),
        };
        let claude = row(&linked, Client::ClaudeCode);
        assert_eq!(claude.lead, Lead::Installed);
        assert_eq!(claude.text, "This copy is a link to ~/dotfiles/skill.");
        assert_eq!(
            claude.ask_remove.expect("a question").body,
            format!("{CLAUDE_FOLDER} is a link to ~/dotfiles/skill. Removing it leaves the files there.")
        );
    }

    #[test]
    fn given_something_in_the_way_when_shown_then_the_row_names_it() {
        let blocked = SkillState::Blocked {
            reason: "~/.claude/skills: it is a file".to_owned(),
        };
        let claude = row(&blocked, Client::ClaudeCode);
        assert_eq!(claude.lead, Lead::Install);
        assert_eq!(claude.text, "It cannot be installed. ~/.claude/skills: it is a file.");
    }

    #[test]
    fn given_a_changed_copy_when_asked_who_waits_then_only_an_update_counts() {
        let update = SkillState::Changed { update: true };
        let kept = SkillState::Changed { update: false };
        assert_eq!(waiting(&view(update.clone(), update.clone())), Some(Client::ClaudeCode));
        assert_eq!(waiting(&view(kept.clone(), update)), Some(Client::OpenCode));
        assert_eq!(waiting(&view(kept, SkillState::Installed)), None);
    }
}
