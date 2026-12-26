//! preman's own skill for coding agents, and the one place that puts it on disk (record 147).
//!
//! A front end asks three things: which agents this machine has ([`Machine::found`]), what is at
//! the folder each of them reads ([`places`], [`inspect`]), and to change it ([`install`],
//! [`remove`], and [`update`] for a front end that does it unasked). A folder that holds anything a
//! person could lose is an [`Installed::Refused`] or a [`Removed::Refused`] carrying the [`State`],
//! and the front end words it; only a disk that says no is an error.

mod agent;
mod change;
mod lock;
mod skill;
mod state;

pub use agent::{Agent, Machine, Place, Platform, Scope, places, project_root};
pub use change::{Installed, Removed, Updated, install, install_over, remove, remove_over, update};
pub use skill::{SKILL_NAME, Skill};
pub use state::{MANIFEST_FILE, State, inspect};
