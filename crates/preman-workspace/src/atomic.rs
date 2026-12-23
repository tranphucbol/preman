//! Port of `atomic.ts` and `bundled.ts`: the sibling-temp-file write, and the vendored
//! `google/protobuf` root.

use std::fs::File;
use std::io::{ErrorKind, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use preman_errors::{Exit, PremanError};

use super::path;
use super::text::{exists, io_message};

pub const TEMP_SUFFIX: &str = ".preman-tmp";

/// `writeFileAtomic`: a crash leaves the old file or the new one, never half of either.
pub fn write_file_atomic(file: &str, contents: &str) -> Result<(), PremanError> {
    // What an error calls the temp file: its real name tells nobody anything.
    let named = format!("{file}{TEMP_SUFFIX}");
    let attempt = (|| {
        let dir = path::dirname(file);
        std::fs::create_dir_all(&dir).map_err(|e| io_message(&e, "mkdir", &dir))?;
        let (temp, mut open) = temp_in(&dir).map_err(|e| io_message(&e, "open", &named))?;
        let written = open
            .write_all(contents.as_bytes())
            .map_err(|e| io_message(&e, "open", &named));
        drop(open);
        // Node names both ends: `rename 'temp' -> 'file'`.
        let moved = written.and_then(|()| {
            std::fs::rename(&temp, file)
                .map_err(|e| io_message(&e, "rename", &format!("{named}' -> '{file}")))
        });
        if moved.is_err() {
            // Best effort: the write is already the failure, so this must not mask it.
            let _ = std::fs::remove_file(&temp);
        }
        moved
    })();
    attempt.map_err(|message| {
        PremanError::new(format!("failed to write {file}: {message}"))
            .with_exit_code(Exit::Cli)
            .with_details(["the original file was left untouched"])
    })
}

/// A new temp file in `dir` that no other writer holds, in this process or another: two that shared
/// one could move the other's half-written text into place.
fn temp_in(dir: &str) -> std::io::Result<(String, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path::join(&[
            dir,
            &format!(".{}-{unique}{TEMP_SUFFIX}", std::process::id()),
        ]);
        match File::create_new(&temp) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|file| (temp, file)),
        }
    }
}

const VENDOR_DIR: &str = "vendor";
const GOOGLE_PROTOS_DIR: &str = "google-protos";
/// Where a bundle puts its resources, relative to the directory holding the executable: Tauri's
/// macOS `.app` keeps them in `Contents/Resources` beside `Contents/MacOS`, and its `.deb` and
/// AppImage in `usr/lib/<productName>` beside `usr/bin`. Windows keeps them beside the `.exe`,
/// which is the first candidate already.
const BUNDLE_RESOURCE_DIRS: [&[&str]; 2] = [&["..", "Resources"], &["..", "lib", "preman"]];

/// Where an installed preman keeps its bundled protos, given the directory its executable is in:
/// beside it, then where a desktop bundle keeps its resources. First match wins.
pub fn installed_proto_roots(exe_dir: &str) -> Vec<String> {
    std::iter::once(&[][..])
        .chain(BUNDLE_RESOURCE_DIRS)
        .map(|hop| {
            let mut parts = vec![exe_dir];
            parts.extend_from_slice(hop);
            parts.extend([VENDOR_DIR, GOOGLE_PROTOS_DIR]);
            path::resolve(&parts)
        })
        .collect()
}

/// `bundledProtoRoot`. The TypeScript looks beside its own module; a native library has no such
/// place, so this looks where an installed preman keeps them (`installed_proto_roots`) and then
/// in this crate's `vendor`, which is where the TypeScript finds them when it runs from source.
///
/// The executable is looked at where its links lead first: the desktop app links
/// `~/.local/bin/preman` to the CLI it keeps with its protos (record 102), and `current_exe`
/// answers with the link's own path on macOS.
pub fn bundled_proto_root() -> Option<&'static str> {
    static ROOT: OnceLock<Option<String>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok();
        let resolved = exe.as_ref().and_then(|exe| std::fs::canonicalize(exe).ok());
        let mut candidates: Vec<String> = [resolved, exe]
            .into_iter()
            .flatten()
            .filter_map(|exe| Some(installed_proto_roots(&exe.parent()?.to_string_lossy())))
            .flatten()
            .collect();
        candidates.push(path::resolve(&[
            env!("CARGO_MANIFEST_DIR"),
            VENDOR_DIR,
            GOOGLE_PROTOS_DIR,
        ]));
        candidates.into_iter().find(|candidate| exists(candidate))
    })
    .as_deref()
}

/// `withBundledProtoRoot`.
pub fn with_bundled_proto_root(dirs: &[String]) -> Vec<String> {
    let mut out = dirs.to_vec();
    out.extend(bundled_proto_root().map(str::to_string));
    out
}
