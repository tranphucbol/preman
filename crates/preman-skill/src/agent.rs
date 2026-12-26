//! The coding agents preman installs for, where each reads skills, and which are on this machine.

use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use preman_errors::PremanError;

use crate::skill::SKILL_NAME;

const SKILLS_DIR: &str = "skills";
const CLAUDE_DIR: &str = ".claude";
const AGENTS_DIR: &str = ".agents";
const GIT_DIR: &str = ".git";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Agent {
    Claude,
    Codex,
    Cursor,
    OpenCode,
}

impl Agent {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Cursor, Self::OpenCode];

    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::OpenCode => "opencode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.id() == id)
    }

    fn programs(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["claude"],
            Self::Codex => &["codex"],
            Self::Cursor => &["cursor", "cursor-agent"],
            Self::OpenCode => &["opencode"],
        }
    }

    /// Claude Code reads its own folder; the other three read the shared `.agents`.
    fn dir_name(self) -> &'static str {
        match self {
            Self::Claude => CLAUDE_DIR,
            Self::Codex | Self::Cursor | Self::OpenCode => AGENTS_DIR,
        }
    }
}

/// Which system's rules apply. An argument, so that every rule is tested on every system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    pub fn here() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    /// The agents are Node, Rust and Go programs, which take a Windows home from `USERPROFILE` and
    /// ignore the `HOME` a Unix shell sets there.
    fn home_variable(self) -> &'static str {
        match self {
            Self::Unix => "HOME",
            Self::Windows => "USERPROFILE",
        }
    }

    fn path_separator(self) -> char {
        match self {
            Self::Unix => ':',
            Self::Windows => ';',
        }
    }

    fn program_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Unix => &[""],
            Self::Windows => &[".exe", ".cmd", ".bat"],
        }
    }
}

/// The home folder and what tells whether an agent is installed.
#[derive(Debug, Clone)]
pub struct Machine {
    platform: Platform,
    home: PathBuf,
    claude: PathBuf,
    codex: PathBuf,
    opencode: PathBuf,
    search_path: Vec<PathBuf>,
}

impl Machine {
    /// This process's machine.
    pub fn here() -> Result<Self, PremanError> {
        Self::new(
            Platform::here(),
            |name| std::env::var_os(name),
            std::env::home_dir(),
        )
    }

    /// `fallback_home` is used when the environment names no home folder.
    pub fn new(
        platform: Platform,
        variable: impl Fn(&str) -> Option<OsString>,
        fallback_home: Option<PathBuf>,
    ) -> Result<Self, PremanError> {
        let set = |name: &str| variable(name).filter(|value| !value.is_empty());
        let home = set(platform.home_variable())
            .map(PathBuf::from)
            .or(fallback_home.filter(|home| !home.as_os_str().is_empty()))
            .ok_or_else(|| {
                PremanError::new("this machine names no home folder")
                    .with_details([format!("{} is not set", platform.home_variable())])
            })?;
        let dir = |name: &str, default: &[&str]| {
            set(name).map_or_else(
                || {
                    default
                        .iter()
                        .fold(home.clone(), |path, part| path.join(part))
                },
                PathBuf::from,
            )
        };
        let search_path = set("PATH")
            .map(|path| {
                path.to_string_lossy()
                    .split(platform.path_separator())
                    .map(|entry| entry.trim_matches('"'))
                    .filter(|entry| !entry.is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            platform,
            claude: dir("CLAUDE_CONFIG_DIR", &[CLAUDE_DIR]),
            codex: dir("CODEX_HOME", &[".codex"]),
            opencode: dir("XDG_CONFIG_HOME", &[".config"]).join("opencode"),
            home,
            search_path,
        })
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Whether `agent` is here: its settings folder exists, or its program is on `PATH`.
    pub fn has(&self, agent: Agent) -> bool {
        let settings = match agent {
            Agent::Claude => self.claude.clone(),
            Agent::Codex => self.codex.clone(),
            Agent::Cursor => self.home.join(".cursor"),
            Agent::OpenCode => self.opencode.clone(),
        };
        settings.is_dir() || agent.programs().iter().any(|name| self.on_path(name))
    }

    pub fn found(&self) -> Vec<Agent> {
        Agent::ALL
            .into_iter()
            .filter(|agent| self.has(*agent))
            .collect()
    }

    fn on_path(&self, program: &str) -> bool {
        self.search_path.iter().any(|dir| {
            self.platform
                .program_suffixes()
                .iter()
                .any(|suffix| dir.join(format!("{program}{suffix}")).is_file())
        })
    }
}

/// Where a skill is installed: for the person, or for everyone who works in a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Home,
    Project(PathBuf),
}

/// One skill folder and the agents that read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub dir: PathBuf,
    /// Every agent that reads this folder, also the ones the caller did not name.
    pub agents: Vec<Agent>,
    /// The repository a project's folder has to stay in.
    pub(crate) within: Option<PathBuf>,
}

/// The folders of `agents`, each once: three of the agents share one.
pub fn places(machine: &Machine, scope: &Scope, agents: &[Agent]) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for agent in agents {
        let dir = skill_dir(machine, scope, *agent);
        if places.iter().any(|place| place.dir == dir) {
            continue;
        }
        places.push(Place {
            agents: Agent::ALL
                .into_iter()
                .filter(|other| skill_dir(machine, scope, *other) == dir)
                .collect(),
            dir,
            within: match scope {
                Scope::Home => None,
                Scope::Project(root) => Some(root.clone()),
            },
        });
    }
    places
}

fn skill_dir(machine: &Machine, scope: &Scope, agent: Agent) -> PathBuf {
    let settings = match (scope, agent) {
        (Scope::Home, Agent::Claude) => machine.claude.clone(),
        (Scope::Home, _) => machine.home.join(agent.dir_name()),
        (Scope::Project(root), _) => root.join(agent.dir_name()),
    };
    settings.join(SKILLS_DIR).join(SKILL_NAME)
}

/// The repository `dir` is in: the nearest folder up that holds `.git`, a folder in a clone and a
/// file in a worktree. Every agent reads a project's skills up to there.
pub fn project_root(dir: &Path) -> Result<PathBuf, PremanError> {
    // The folder above `repo/..` is not `repo`, which is what the text of the path says.
    let real = if dir.components().any(|part| part == Component::ParentDir) {
        fs::canonicalize(dir).map_err(|error| {
            PremanError::new(format!("cannot read {}", dir.display()))
                .with_details([error.to_string()])
        })?
    } else {
        dir.to_path_buf()
    };
    real.ancestors()
        .find(|ancestor| ancestor.join(GIT_DIR).exists())
        .map(Path::to_path_buf)
        .ok_or_else(|| PremanError::new(format!("{} is not in a git repository", dir.display())))
}
