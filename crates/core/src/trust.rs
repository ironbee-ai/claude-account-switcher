//! Carrying "Yes, I trust this folder" from one account to the others.
//!
//! Claude Code keeps that answer per account, in the account's
//! `.claude.json`. Without this, the first time a conversation moves to
//! another account in some folder, Claude stops at the trust question and the
//! move is no longer hands-free. The accounts belong to one user on one
//! machine, so an answer given under one of them is taken to hold for all.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};

use crate::paths::write_atomic;

/// Claude Code guards `.claude.json` with a `<file>.lock` directory while it
/// writes. One older than this was left behind by a process that is gone.
const STALE_LOCK: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
pub enum Carried {
    /// The target now trusts the folder (named by the key that was copied).
    Copied(PathBuf),
    AlreadyTrusted,
    /// No source account trusts the folder: Claude will ask, as it should.
    NotTrusted,
    /// The target's file is being written by Claude right now; left alone.
    Busy,
}

/// Make the account whose state is in `target` trust `folder` if one of
/// `sources` already does.
pub fn carry(sources: &[PathBuf], target: &Path, folder: &Path) -> Result<Carried> {
    let folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut state = read(target)?;
    if trusted_key(&state, &folder).is_some() {
        return Ok(Carried::AlreadyTrusted);
    }
    let Some(key) = sources
        .iter()
        .filter_map(|source| read(source).ok())
        .find_map(|source| trusted_key(&source, &folder))
    else {
        return Ok(Carried::NotTrusted);
    };

    let Some(_lock) = Lock::take(target) else {
        return Ok(Carried::Busy);
    };
    // Read again under the lock: Claude may have written since the check above.
    state = read(target)?;
    let projects = state
        .entry("projects")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("unrecognised projects in {}", target.display()))?;
    let entry = projects.entry(key.to_string_lossy()).or_insert_with(|| json!({}));
    let entry = entry
        .as_object_mut()
        .with_context(|| format!("unrecognised project entry in {}", target.display()))?;
    entry.insert("hasTrustDialogAccepted".into(), json!(true));

    let mut text = serde_json::to_string_pretty(&state)?;
    text.push('\n');
    write_atomic(target, text.as_bytes()).with_context(|| format!("cannot write {}", target.display()))?;
    Ok(Carried::Copied(key))
}

fn read(file: &Path) -> Result<Map<String, Value>> {
    match fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} is not a JSON object", file.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// The folder itself or its nearest parent that the account trusts: Claude
/// Code treats a folder inside a trusted one as trusted.
fn trusted_key(state: &Map<String, Value>, folder: &Path) -> Option<PathBuf> {
    let projects = state.get("projects")?.as_object()?;
    folder
        .ancestors()
        .find(|path| {
            projects
                .get(path.to_string_lossy().as_ref())
                .and_then(|entry| entry.get("hasTrustDialogAccepted"))
                .and_then(Value::as_bool)
                == Some(true)
        })
        .map(Path::to_path_buf)
}

/// Holds Claude Code's lock on a `.claude.json` for the length of one edit.
struct Lock(Option<PathBuf>);

impl Lock {
    /// `None` when Claude holds the lock right now.
    fn take(file: &Path) -> Option<Self> {
        let mut name = file.as_os_str().to_owned();
        name.push(".lock");
        let dir = PathBuf::from(name);
        match fs::create_dir(&dir) {
            Ok(()) => Some(Self(Some(dir))),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let age = fs::metadata(&dir)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|modified| SystemTime::now().duration_since(modified).ok());
                // A stale lock is not ours to remove; nobody is writing, so go ahead without one.
                (age? >= STALE_LOCK).then_some(Self(None))
            }
            // The lock cannot be created at all (read-only folder): the edit would fail too.
            Err(_) => None,
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = fs::remove_dir(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cas-trust-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("work").join("app")).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    fn state(file: &Path, trusted: &[&Path]) {
        let projects: Map<String, Value> = trusted
            .iter()
            .map(|p| (p.to_string_lossy().into_owned(), json!({"hasTrustDialogAccepted": true, "allowedTools": []})))
            .collect();
        fs::write(file, json!({"oauthAccount": {"emailAddress": "x"}, "projects": projects}).to_string()).unwrap();
    }

    fn trusts(file: &Path, key: &Path) -> bool {
        let json: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        json["projects"][key.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == json!(true)
    }

    #[test]
    fn answer_given_under_one_account_reaches_another() {
        let root = scratch("copy");
        let (app, source, target) = (root.join("work").join("app"), root.join("a.json"), root.join("b.json"));
        state(&source, &[&app]);
        state(&target, &[]);

        assert_eq!(carry(&[source.clone()], &target, &app).unwrap(), Carried::Copied(app.clone()));
        assert!(trusts(&target, &app));
        let json: Value = serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(json["oauthAccount"]["emailAddress"], "x", "the rest of the file is kept");
        assert!(!root.join("b.json.lock").exists(), "lock is released");

        assert_eq!(carry(&[source], &target, &app).unwrap(), Carried::AlreadyTrusted);
    }

    #[test]
    fn trust_in_a_parent_folder_counts_and_is_copied_as_given() {
        let root = scratch("parent");
        let (work, app) = (root.join("work"), root.join("work").join("app"));
        let (source, target) = (root.join("a.json"), root.join("b.json"));
        state(&source, &[&work]);
        state(&target, &[]);
        assert_eq!(carry(&[source], &target, &app).unwrap(), Carried::Copied(work.clone()));
        assert!(trusts(&target, &work) && !trusts(&target, &app));
    }

    #[test]
    fn nothing_is_invented_when_no_account_trusts_the_folder() {
        let root = scratch("none");
        let (app, source, target) = (root.join("work").join("app"), root.join("a.json"), root.join("b.json"));
        state(&source, &[]);
        state(&target, &[]);
        let before = fs::read_to_string(&target).unwrap();
        assert_eq!(carry(&[source, root.join("missing.json")], &target, &app).unwrap(), Carried::NotTrusted);
        assert_eq!(fs::read_to_string(&target).unwrap(), before);
    }

    #[test]
    fn a_file_claude_is_writing_is_left_alone() {
        let root = scratch("busy");
        let (app, source, target) = (root.join("work").join("app"), root.join("a.json"), root.join("b.json"));
        state(&source, &[&app]);
        state(&target, &[]);
        fs::create_dir(root.join("b.json.lock")).unwrap();
        assert_eq!(carry(&[source], &target, &app).unwrap(), Carried::Busy);
        assert!(!trusts(&target, &app));
        assert!(root.join("b.json.lock").exists(), "someone else's lock is not removed");
    }
}
