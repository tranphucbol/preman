//! Several changes to the workspace that count as one: when a step fails, the ones before it are
//! undone, so a refused edit leaves the files as they were.

use preman_errors::PremanError;
use preman_workspace::atomic::write_file_atomic;
use preman_workspace::path;
use preman_workspace::text::{exists, read_utf8};

use super::{io_error, rename_path};

enum Done {
    Made(String),
    Renamed {
        from: String,
        to: String,
    },
    Copied(String),
    Wrote {
        file: String,
        before: Option<String>,
    },
}

impl Done {
    fn undo(self) -> Result<(), PremanError> {
        match self {
            // One that got something else in the meantime stays.
            Done::Made(dir) => {
                let _ = std::fs::remove_dir(dir);
                Ok(())
            }
            Done::Renamed { from, to } => rename_path(&to, &from),
            Done::Copied(file) | Done::Wrote { file, before: None } => {
                std::fs::remove_file(&file).map_err(|e| io_error(&e, "unlink", &file))
            }
            Done::Wrote {
                file,
                before: Some(text),
            } => write_file_atomic(&file, &text),
        }
    }
}

#[derive(Default)]
pub(super) struct Journal {
    done: Vec<Done>,
}

impl Journal {
    /// Runs `work`, and undoes what it did when it fails.
    pub(super) fn all_or_nothing<T>(
        work: impl FnOnce(&mut Self) -> Result<T, PremanError>,
    ) -> Result<T, PremanError> {
        let mut journal = Self::default();
        work(&mut journal).map_err(|error| {
            let stuck: Vec<String> = journal
                .done
                .into_iter()
                .rev()
                .filter_map(|done| done.undo().err())
                .map(|error| format!("could not be undone: {}", error.message))
                .collect();
            if stuck.is_empty() {
                return error;
            }
            let details = error.details.clone().into_iter().chain(stuck);
            error.with_details(details)
        })
    }

    /// `mkdir -p`.
    pub(super) fn make_dir(&mut self, dir: &str) -> Result<(), PremanError> {
        let mut missing = Vec::new();
        let mut at = dir.to_owned();
        while !exists(&at) {
            let parent = path::dirname(&at);
            missing.push(at);
            at = parent;
        }
        for dir in missing.into_iter().rev() {
            std::fs::create_dir(&dir).map_err(|e| io_error(&e, "mkdir", &dir))?;
            self.done.push(Done::Made(dir));
        }
        Ok(())
    }

    pub(super) fn rename(&mut self, from: &str, to: &str) -> Result<(), PremanError> {
        rename_path(from, to)?;
        self.done.push(Done::Renamed {
            from: from.to_owned(),
            to: to.to_owned(),
        });
        Ok(())
    }

    pub(super) fn copy(&mut self, from: &str, to: &str) -> Result<(), PremanError> {
        std::fs::copy(from, to).map_err(|e| io_error(&e, "copy", from))?;
        self.done.push(Done::Copied(to.to_owned()));
        Ok(())
    }

    pub(super) fn write(&mut self, file: &str, text: &str) -> Result<(), PremanError> {
        let before = if exists(file) {
            Some(read_utf8(file).map_err(PremanError::new)?)
        } else {
            None
        };
        self.make_dir(&path::dirname(file))?;
        write_file_atomic(file, text)?;
        self.done.push(Done::Wrote {
            file: file.to_owned(),
            before,
        });
        Ok(())
    }
}
