//! The skill for coding agents in the app (record 147): Settings → MCP installs and removes it, and
//! every start brings a copy nobody changed up to this app's. What is in a folder, and what may be
//! written there, is `preman-skill`'s to say, as it is for `preman skill`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use preman_errors::PremanError;
use preman_skill::{Agent, Installed, Machine, Place, Removed, Scope, Skill, State as Held, Updated, inspect, places};
use protocol::EngineError;
use protocol::skill::{SkillAgent, SkillCopy, SkillState, SkillView};
use tauri::State;

use crate::diagnostics::{Diagnostics, Level};

const HOME_SHORT: &str = "~";
const NOTHING_DONE: &str = "nothing in it was changed; look at it again";

/// Why the update of a folder failed, the error's own lines.
type Failures = BTreeMap<PathBuf, Vec<String>>;

/// The e2e build's home folder: a spec must never reach the agents of whoever runs it, so without
/// the variable it is a folder in the throwaway profile. A release build has neither.
#[cfg(feature = "e2e")]
const HOME_ENV: &str = "PREMAN_SKILL_HOME";
#[cfg(feature = "e2e")]
const PROFILE_HOME: &str = "home";

/// What the reader asked for, as the failure names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Install,
    Remove,
}

impl Change {
    fn verb(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Remove => "remove",
        }
    }
}

pub struct Skills {
    skill: Skill,
    /// The error is a machine with no home folder.
    machine: Result<Machine, PremanError>,
    /// `None` until the start's update has run. Held through every change, so a look at the folders
    /// waits for one that is under way.
    failures: Mutex<Option<Failures>>,
}

impl Skills {
    pub fn here(version: &str) -> Self {
        Self::new(Skill::embedded(version), machine())
    }

    fn new(skill: Skill, machine: Result<Machine, PremanError>) -> Self {
        Self {
            skill,
            machine,
            failures: Mutex::default(),
        }
    }

    fn failures(&self) -> MutexGuard<'_, Option<Failures>> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn machine(&self) -> Result<&Machine, EngineError> {
        self.machine.as_ref().map_err(|error| EngineError {
            message: error.message.clone(),
            details: error.details.clone(),
            exit_code: error.exit_code.code(),
        })
    }

    /// Only a copy that is still what an earlier preman wrote is touched: one the reader changed is
    /// theirs, and one that is not there was not asked for. The first call is the start's. A later
    /// one tries only the folders that failed, so the row stops saying so once the cause is gone.
    fn update_untouched(&self, log: &Diagnostics) {
        let Ok(machine) = &self.machine else { return };
        let mut failures = self.failures();
        let before = failures.take();
        let mut now = Failures::new();
        for place in places(machine, &Scope::Home, &Agent::ALL) {
            if before.as_ref().is_some_and(|before| !before.contains_key(&place.dir)) {
                continue;
            }
            match preman_skill::update(&self.skill, &place) {
                Ok(Updated::Updated { from, .. }) => log.write(
                    Level::Info,
                    &format!(
                        "the skill was updated from {from} to {}: {}",
                        self.skill.version,
                        place.dir.display()
                    ),
                ),
                Ok(Updated::Left(_)) => {}
                Err(error) => {
                    let why = lines(error);
                    log.write(Level::Warn, &format!("the skill was not updated: {}", why.join("; ")));
                    now.insert(place.dir, why);
                }
            }
        }
        *failures = Some(now);
    }

    fn view(&self) -> Result<SkillView, EngineError> {
        let machine = self.machine()?;
        let failures = self.failures();
        let copies = places(machine, &Scope::Home, &Agent::ALL)
            .into_iter()
            .map(|place| SkillCopy {
                state: self.state(machine, &place),
                failed: failures
                    .as_ref()
                    .and_then(|failures| failures.get(&place.dir))
                    .cloned()
                    .unwrap_or_default(),
                folder: short(machine.home(), &place.dir),
                agents: place
                    .agents
                    .iter()
                    .map(|agent| SkillAgent {
                        id: agent.id().to_owned(),
                        found: machine.has(*agent),
                    })
                    .collect(),
            })
            .collect();
        Ok(SkillView { copies })
    }

    fn state(&self, machine: &Machine, place: &Place) -> SkillState {
        match inspect(&self.skill, place) {
            Ok(held) => described(machine, &held),
            Err(error) => SkillState::Blocked {
                reason: lines(error).join(": "),
            },
        }
    }

    /// `asked` is the state the page's question described when the reader said yes to it. When
    /// something else is there now, the yes was not for that, and nothing is done. Without a
    /// question only what is untouched is replaced or removed.
    fn change(&self, change: Change, agent: &str, asked: Option<&SkillState>) -> Result<SkillView, EngineError> {
        let machine = self.machine()?;
        let agent = Agent::from_id(agent).ok_or_else(|| EngineError {
            message: format!("no agent is called \"{agent}\""),
            details: Vec::new(),
            exit_code: 1,
        })?;
        for place in places(machine, &Scope::Home, &[agent]) {
            let mut failures = self.failures();
            let done = match asked {
                None => self.untouched(change, machine, &place),
                Some(asked) => self.agreed(change, machine, &place, asked),
            };
            if let Err(details) = done {
                return Err(EngineError {
                    message: format!("Could not {} the skill for {}", change.verb(), names(&place.agents)),
                    details,
                    exit_code: 1,
                });
            }
            if let Some(failures) = failures.as_mut() {
                failures.remove(&place.dir);
            }
        }
        self.view()
    }

    fn untouched(&self, change: Change, machine: &Machine, place: &Place) -> Result<(), Vec<String>> {
        let refused = match change {
            Change::Install => refused_install(preman_skill::install(&self.skill, place, false)),
            Change::Remove => refused_removal(preman_skill::remove(&self.skill, place, false)),
        };
        match refused.map_err(lines)? {
            None => Ok(()),
            Some(held) => Err(vec![refusal(machine, place, &held)]),
        }
    }

    /// Looks once to know what the page's state stands for; the crate then looks again under its
    /// lock, where no other preman can change the folder.
    fn agreed(&self, change: Change, machine: &Machine, place: &Place, asked: &SkillState) -> Result<(), Vec<String>> {
        let seen = inspect(&self.skill, place).map_err(lines)?;
        let refused = if described(machine, &seen) != *asked {
            Some(seen)
        } else {
            match change {
                Change::Install => refused_install(preman_skill::install_over(&self.skill, place, &seen)),
                Change::Remove => refused_removal(preman_skill::remove_over(&self.skill, place, &seen)),
            }
            .map_err(lines)?
        };
        match refused {
            None => Ok(()),
            Some(_) => Err(vec![
                format!(
                    "{} changed after the question was asked",
                    short(machine.home(), &place.dir)
                ),
                NOTHING_DONE.to_owned(),
            ]),
        }
    }
}

fn refused_install(done: Result<Installed, PremanError>) -> Result<Option<Held>, PremanError> {
    done.map(|done| match done {
        Installed::Refused(held) => Some(held),
        _ => None,
    })
}

fn refused_removal(done: Result<Removed, PremanError>) -> Result<Option<Held>, PremanError> {
    done.map(|done| match done {
        Removed::Refused(held) => Some(held),
        _ => None,
    })
}

fn described(machine: &Machine, held: &Held) -> SkillState {
    match held.clone() {
        Held::NotInstalled => SkillState::Missing,
        Held::Installed | Held::Newer { .. } => SkillState::Installed,
        Held::Older { .. } => SkillState::Outdated,
        Held::Changed { version, files, update } => SkillState::Changed { version, files, update },
        Held::Foreign { files } => SkillState::Foreign { files },
        Held::Linked { to, current } => SkillState::Linked {
            to: short(machine.home(), &to),
            current,
        },
        Held::Blocked { path, why } => SkillState::Blocked {
            reason: format!("{}: {why}", short(machine.home(), &path)),
        },
    }
}

#[cfg(not(feature = "e2e"))]
fn machine() -> Result<Machine, PremanError> {
    Machine::here()
}

#[cfg(feature = "e2e")]
fn machine() -> Result<Machine, PremanError> {
    let home = std::env::var_os(HOME_ENV)
        .filter(|home| !home.is_empty())
        .map_or_else(|| crate::profile_dir().0.join(PROFILE_HOME), PathBuf::from);
    Machine::new(preman_skill::Platform::here(), |_| None, Some(home))
}

fn lines(error: PremanError) -> Vec<String> {
    std::iter::once(error.message).chain(error.details).collect()
}

fn refusal(machine: &Machine, place: &Place, held: &Held) -> String {
    let folder = short(machine.home(), &place.dir);
    match held {
        Held::Blocked { path, why } => format!("{}: {why}", short(machine.home(), path)),
        Held::Linked { to, .. } => format!("{folder} is a link to {}", short(machine.home(), to)),
        Held::Newer { version } => format!("{folder} is from preman {version}, which is newer than this app"),
        Held::Foreign { .. } => format!("preman did not write {folder}"),
        _ => format!("{folder} was changed outside preman"),
    }
}

fn short(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => Path::new(HOME_SHORT).join(rest).display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// `Codex, Cursor and OpenCode`.
fn names(agents: &[Agent]) -> String {
    let labels: Vec<&str> = agents.iter().map(|agent| agent.label()).collect();
    match labels.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => labels.concat(),
    }
}

/// Started once the app is up, on a thread of its own: another preman may hold a folder for seconds,
/// and the start never waits for that. A folder that cannot be written is a line in the log and a
/// word in Settings.
pub fn update_in_background(skills: Arc<Skills>, log: Arc<Diagnostics>) {
    std::thread::spawn(move || skills.update_untouched(&log));
}

#[tauri::command(async)]
pub fn skill_view(skills: State<'_, Arc<Skills>>, shell: State<'_, crate::Shell>) -> Result<SkillView, EngineError> {
    // Settings may be open before the start's update has ended, or begun.
    skills.update_untouched(&shell.diagnostics);
    skills.view()
}

#[tauri::command(async)]
pub fn install_skill(
    skills: State<'_, Arc<Skills>>,
    shell: State<'_, crate::Shell>,
    agent: String,
    asked: Option<SkillState>,
) -> Result<SkillView, EngineError> {
    changed(&skills, &shell, Change::Install, &agent, asked.as_ref())
}

#[tauri::command(async)]
pub fn remove_skill(
    skills: State<'_, Arc<Skills>>,
    shell: State<'_, crate::Shell>,
    agent: String,
    asked: Option<SkillState>,
) -> Result<SkillView, EngineError> {
    changed(&skills, &shell, Change::Remove, &agent, asked.as_ref())
}

fn changed(
    skills: &Skills,
    shell: &crate::Shell,
    change: Change,
    agent: &str,
    asked: Option<&SkillState>,
) -> Result<SkillView, EngineError> {
    let view = skills.change(change, agent, asked);
    match &view {
        Ok(_) => shell.note(Level::Info, &format!("skill: {} for {agent} done", change.verb())),
        Err(error) => shell.note(
            Level::Error,
            &format!("{}: {}", error.message, error.details.join("; ")),
        ),
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use preman_skill::{MANIFEST_FILE, Platform, SKILL_NAME};
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    const OLD: &str = "0.1.0";
    const NEW: &str = "0.2.0";
    const SKILL_FILE: &str = "SKILL.md";
    const OLD_TEXT: &str = "the old skill";
    const NEW_TEXT: &str = "the new skill";
    const EDIT: &str = "my own words";
    /// Far below the seconds a held folder is waited for.
    #[cfg(unix)]
    const AT_ONCE: Duration = Duration::from_secs(1);

    struct Home {
        dir: tempfile::TempDir,
        log: Arc<Diagnostics>,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("a temp dir");
            let log = Arc::new(Diagnostics::new(dir.path().join("logs")));
            Self { dir, log }
        }

        fn skills(&self, version: &str, text: &str) -> Skills {
            let home = self.dir.path().join("home");
            std::fs::create_dir_all(&home).expect("a home");
            Skills::new(
                Skill::new(version, [(SKILL_FILE, text)]),
                Machine::new(Platform::here(), |_| None, Some(home)),
            )
        }

        fn old(&self) -> Skills {
            self.skills(OLD, OLD_TEXT)
        }

        fn new_app(&self) -> Skills {
            self.skills(NEW, NEW_TEXT)
        }

        fn folder(&self, agents_dir: &str) -> PathBuf {
            self.dir
                .path()
                .join("home")
                .join(agents_dir)
                .join("skills")
                .join(SKILL_NAME)
        }

        fn claude(&self) -> PathBuf {
            self.folder(".claude")
        }

        fn shared(&self) -> PathBuf {
            self.folder(".agents")
        }

        fn logged(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("logs").join(crate::diagnostics::LOG_FILE)).unwrap_or_default()
        }
    }

    fn text(folder: &Path) -> String {
        std::fs::read_to_string(folder.join(SKILL_FILE)).unwrap_or_default()
    }

    fn states(skills: &Skills) -> Vec<SkillState> {
        let view = skills.view().expect("a view");
        view.copies.into_iter().map(|copy| copy.state).collect()
    }

    /// An old copy whose file was edited.
    fn edited(update: bool) -> SkillState {
        SkillState::Changed {
            version: OLD.to_owned(),
            files: vec![SKILL_FILE.to_owned()],
            update,
        }
    }

    fn foreign() -> SkillState {
        SkillState::Foreign {
            files: vec![SKILL_FILE.to_owned()],
        }
    }

    /// The yes to a question about `asked`, given when something else is there.
    fn assert_refused(home: &Home, skills: &Skills, asked: &SkillState) {
        let before = text(&home.claude());
        for change in [Change::Install, Change::Remove] {
            let refused = skills.change(change, "claude", Some(asked)).expect_err("refused");
            assert!(
                refused.details[0].ends_with("changed after the question was asked"),
                "{refused:?}"
            );
            assert_eq!(text(&home.claude()), before);
        }
    }

    fn failed(skills: &Skills) -> Vec<Vec<String>> {
        let view = skills.view().expect("a view");
        view.copies.into_iter().map(|copy| copy.failed).collect()
    }

    #[test]
    fn given_an_untouched_older_copy_when_the_app_starts_then_it_is_this_apps() {
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");

        let skills = home.new_app();
        skills.update_untouched(&home.log);

        assert_eq!(text(&home.claude()), NEW_TEXT);
        assert_eq!(states(&skills), [SkillState::Installed, SkillState::Missing]);
        assert!(home.logged().contains("the skill was updated from 0.1.0 to 0.2.0"));
    }

    #[test]
    fn given_a_changed_copy_when_the_app_starts_then_it_is_left_and_an_update_is_offered() {
        let home = Home::new();
        home.old().change(Change::Install, "codex", None).expect("installed");
        std::fs::write(home.shared().join(SKILL_FILE), EDIT).expect("edited");

        let skills = home.new_app();
        skills.update_untouched(&home.log);

        assert_eq!(text(&home.shared()), EDIT);
        assert_eq!(states(&skills), [SkillState::Missing, edited(true)]);
        assert_eq!(home.logged(), "");
    }

    #[test]
    fn given_a_changed_copy_when_a_new_app_has_the_same_skill_then_no_update_is_offered() {
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("edited");

        let skills = home.skills(NEW, OLD_TEXT);
        skills.update_untouched(&home.log);

        assert_eq!(text(&home.claude()), EDIT);
        assert_eq!(states(&skills)[0], edited(false));
    }

    #[test]
    fn given_an_update_that_was_cut_off_when_the_app_starts_then_it_is_finished() {
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        // Killed between the two renames: the old folder is still under its other name.
        let aside = home.claude().with_file_name(format!(".{SKILL_NAME}.preman-old"));
        std::fs::rename(home.claude(), &aside).expect("moved aside");

        let skills = home.new_app();
        skills.update_untouched(&home.log);

        assert_eq!(text(&home.claude()), NEW_TEXT);
        assert!(!aside.exists());
        assert_eq!(states(&skills), [SkillState::Installed, SkillState::Missing]);
    }

    #[cfg(unix)]
    #[test]
    fn given_another_preman_holds_the_folder_when_the_app_starts_then_only_the_row_waits() {
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        let held = std::fs::File::open(home.claude().parent().expect("a parent")).expect("the skills folder");
        held.lock().expect("held");

        let skills = Arc::new(home.new_app());
        let started = Instant::now();
        update_in_background(Arc::clone(&skills), Arc::clone(&home.log));
        assert!(started.elapsed() < AT_ONCE);

        skills.update_untouched(&home.log);
        assert_eq!(text(&home.claude()), OLD_TEXT);
        assert!(
            failed(&skills)[0]
                .iter()
                .any(|line| line.contains("another preman is changing it"))
        );
        assert!(home.logged().contains("the skill was not updated"));

        drop(held);
        skills.update_untouched(&home.log);
        assert_eq!(states(&skills)[0], SkillState::Installed);
        assert_eq!(failed(&skills), [Vec::<String>::new(), Vec::new()]);
    }

    #[test]
    fn given_no_skill_when_the_app_starts_then_nothing_is_written() {
        let home = Home::new();
        let skills = home.new_app();
        skills.update_untouched(&home.log);

        assert_eq!(states(&skills), [SkillState::Missing, SkillState::Missing]);
        assert!(!home.dir.path().join("home").join(".claude").exists());
        assert!(!home.dir.path().join("home").join(".agents").exists());
    }

    #[test]
    fn given_a_folder_preman_did_not_write_when_the_app_starts_then_it_is_left() {
        let home = Home::new();
        std::fs::create_dir_all(home.claude()).expect("a folder");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("a skill");

        let skills = home.new_app();
        skills.update_untouched(&home.log);

        assert_eq!(text(&home.claude()), EDIT);
        assert!(!home.claude().join(MANIFEST_FILE).exists());
        assert_eq!(states(&skills)[0], foreign());
    }

    #[cfg(unix)]
    #[test]
    fn given_a_folder_that_cannot_be_written_when_the_app_starts_then_the_log_and_the_row_say_so() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        home.old().change(Change::Install, "codex", None).expect("installed");
        let locked = home.claude().parent().map(Path::to_path_buf).expect("a parent");
        let mode = |mode| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).expect("a mode");
        mode(0o555);
        // Root writes into any folder, so there is nothing to see there.
        if std::fs::write(locked.join("probe"), "").is_ok() {
            mode(0o755);
            return;
        }

        let skills = home.new_app();
        skills.update_untouched(&home.log);
        let after_start = states(&skills);
        let why = failed(&skills);
        mode(0o755);

        assert_eq!(text(&home.claude()), OLD_TEXT);
        assert_eq!(
            after_start,
            [SkillState::Outdated, SkillState::Installed],
            "the other copy is still updated"
        );
        assert!(why[0].iter().any(|line| line.contains("denied")), "{why:?}");
        assert!(why[1].is_empty());
        assert!(home.logged().contains("the skill was not updated"));

        skills.change(Change::Install, "claude", None).expect("the retry");
        assert_eq!(states(&skills)[0], SkillState::Installed);
        assert!(failed(&skills)[0].is_empty());
        assert_eq!(text(&home.claude()), NEW_TEXT);
    }

    #[test]
    fn given_a_saved_folder_with_the_readers_file_when_the_app_starts_then_the_row_names_it_until_it_is_gone() {
        const MINE: &str = "mine.md";
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        std::fs::write(home.claude().join(MINE), EDIT).expect("added");
        // A killed update, and then another tool put its own copy in place.
        let aside = home.claude().with_file_name(format!(".{SKILL_NAME}.preman-old"));
        std::fs::rename(home.claude(), &aside).expect("moved aside");
        std::fs::create_dir_all(home.claude()).expect("a folder");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("a skill");

        let skills = home.new_app();
        skills.update_untouched(&home.log);

        assert_eq!(states(&skills)[0], foreign());
        let why = failed(&skills)[0].join(" ");
        assert!(
            why.contains(&aside.display().to_string()) && why.contains(MINE),
            "{why}"
        );
        assert_eq!(std::fs::read_to_string(aside.join(MINE)).ok().as_deref(), Some(EDIT));

        std::fs::remove_dir_all(&aside).expect("the reader deletes it");
        skills.update_untouched(&home.log);
        assert_eq!(states(&skills)[0], foreign());
        assert!(failed(&skills)[0].is_empty());
    }

    #[test]
    fn given_a_changed_copy_when_installed_then_only_a_yes_replaces_it() {
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("edited");
        let skills = home.new_app();

        let refused = skills.change(Change::Install, "claude", None).expect_err("refused");
        assert_eq!(refused.message, "Could not install the skill for Claude Code");
        assert!(refused.details[0].ends_with("was changed outside preman"));
        assert_eq!(text(&home.claude()), EDIT);

        skills
            .change(Change::Install, "claude", Some(&edited(true)))
            .expect("replaced");
        assert_eq!(text(&home.claude()), NEW_TEXT);
    }

    #[test]
    fn given_a_copy_changed_since_the_page_looked_when_removed_then_it_stays() {
        let home = Home::new();
        let skills = home.new_app();
        skills.change(Change::Install, "opencode", None).expect("installed");
        std::fs::write(home.shared().join(SKILL_FILE), EDIT).expect("edited");

        let refused = skills.change(Change::Remove, "cursor", None).expect_err("refused");
        assert_eq!(
            refused.message,
            "Could not remove the skill for Codex, Cursor and OpenCode"
        );
        assert_eq!(text(&home.shared()), EDIT);

        let seen = states(&skills)[1].clone();
        let view = skills.change(Change::Remove, "cursor", Some(&seen)).expect("removed");
        assert_eq!(view.copies[1].state, SkillState::Missing);
        assert!(!home.shared().exists());
    }

    #[cfg(unix)]
    #[test]
    fn given_a_link_that_became_a_folder_when_the_answer_comes_then_the_folder_stays() {
        let home = Home::new();
        let skills = home.new_app();
        let elsewhere = home.dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("a folder");
        std::fs::create_dir_all(home.claude().parent().expect("a parent")).expect("the skills folder");
        std::os::unix::fs::symlink(&elsewhere, home.claude()).expect("a link");
        let asked = states(&skills)[0].clone();
        assert_eq!(
            asked,
            SkillState::Linked {
                to: elsewhere.display().to_string(),
                current: false
            }
        );

        std::fs::remove_file(home.claude()).expect("the link goes");
        std::fs::create_dir(home.claude()).expect("a folder");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("the reader's skill");

        assert_refused(&home, &skills, &asked);
        assert_eq!(states(&skills)[0], foreign());
    }

    #[test]
    fn given_a_changed_copy_that_became_a_later_premans_when_the_answer_comes_then_it_stays() {
        let home = Home::new();
        home.old().change(Change::Install, "claude", None).expect("installed");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("edited");
        let skills = home.new_app();
        let asked = states(&skills)[0].clone();

        std::fs::remove_dir_all(home.claude()).expect("removed");
        let later = home.skills("0.3.0", "a later skill");
        later.change(Change::Install, "claude", None).expect("installed");

        assert_refused(&home, &skills, &asked);
    }

    #[test]
    fn given_a_changed_copy_with_another_file_changed_since_when_the_answer_comes_then_it_stays() {
        const SECOND: &str = "second.md";
        let home = Home::new();
        let files = [(SKILL_FILE, OLD_TEXT), (SECOND, OLD_TEXT)];
        let machine = || Machine::new(Platform::here(), |_| None, Some(home.dir.path().join("home")));
        let skills = Skills::new(Skill::new(OLD, files), machine());
        skills.change(Change::Install, "claude", None).expect("installed");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("edited");
        let asked = states(&skills)[0].clone();

        std::fs::write(home.claude().join(SECOND), EDIT).expect("edited too");
        assert_refused(&home, &skills, &asked);
    }

    #[test]
    fn given_a_folder_preman_did_not_write_when_agreed_then_only_the_skills_names_are_replaced_and_removed() {
        const MINE: &str = "mine.md";
        let home = Home::new();
        std::fs::create_dir_all(home.claude()).expect("a folder");
        std::fs::write(home.claude().join(SKILL_FILE), EDIT).expect("a skill");
        std::fs::write(home.claude().join(MINE), EDIT).expect("another file");
        let skills = home.new_app();

        let refused = skills.change(Change::Install, "claude", None).expect_err("refused");
        assert!(refused.details[0].starts_with("preman did not write"));

        skills
            .change(Change::Install, "claude", Some(&foreign()))
            .expect("installed");
        assert_eq!(text(&home.claude()), NEW_TEXT);
        assert_eq!(states(&skills)[0], SkillState::Installed);
        skills.change(Change::Remove, "claude", None).expect("removed");
        assert!(!home.claude().join(SKILL_FILE).exists());
        assert_eq!(
            std::fs::read_to_string(home.claude().join(MINE)).ok().as_deref(),
            Some(EDIT)
        );
    }

    #[test]
    fn given_two_folders_when_viewed_then_each_names_its_agents_and_whether_they_are_here() {
        let home = Home::new();
        let skills = home.new_app();
        std::fs::create_dir_all(home.dir.path().join("home").join(".cursor")).expect("cursor's folder");

        let view = skills.view().expect("a view");
        let agents: Vec<Vec<(&str, bool)>> = view
            .copies
            .iter()
            .map(|copy| copy.agents.iter().map(|each| (each.id.as_str(), each.found)).collect())
            .collect();
        assert_eq!(
            agents,
            [
                vec![("claude", false)],
                vec![("codex", false), ("cursor", true), ("opencode", false)]
            ]
        );
        let folder = Path::new("~").join(".claude").join("skills").join(SKILL_NAME);
        assert_eq!(view.copies[0].folder, folder.display().to_string());
    }

    #[test]
    fn given_no_home_folder_when_viewed_then_it_says_so_and_the_start_goes_on() {
        let home = Home::new();
        let skills = Skills::new(Skill::new(NEW, []), Machine::new(Platform::here(), |_| None, None));
        skills.update_untouched(&home.log);
        assert!(skills.view().is_err());
    }
}
