use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::Path;

/// Folders every account shares with `~/.claude`. Sharing `projects` is what
/// lets a conversation started on one account resume on another.
const SHARED_DIRS: &[&str] = &[
    "projects",
    "file-history",
    "todos",
    "plans",
    "skills",
    "agents",
    "commands",
    "plugins",
];

/// Files are linked only once they exist in `~/.claude`; `cas run` re-checks
/// on every launch, so one created later is picked up then.
const SHARED_FILES: &[&str] = &["settings.json", "CLAUDE.md", "keybindings.json", "history.jsonl"];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LinkOutcome {
    /// Links created by this call.
    pub linked: Vec<String>,
    /// Items the account folder already has as real files or as links to
    /// somewhere else. Left untouched: they may hold data.
    pub conflicts: Vec<String>,
}

/// Point the shared items of `profile_dir` at `source` (`~/.claude`).
/// Login state (`.claude.json`, the Keychain entry) is never shared.
pub fn link_shared(source: &Path, profile_dir: &Path) -> io::Result<LinkOutcome> {
    fs::create_dir_all(profile_dir)?;
    let mut outcome = LinkOutcome::default();

    let dirs = SHARED_DIRS.iter().map(|name| (*name, true));
    let files = SHARED_FILES.iter().map(|name| (*name, false));
    for (name, is_dir) in dirs.chain(files) {
        let target = source.join(name);
        if is_dir {
            fs::create_dir_all(&target)?;
        } else if !target.exists() {
            continue;
        }

        let link = profile_dir.join(name);
        match fs::symlink_metadata(&link) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                symlink(&target, &link)?;
                outcome.linked.push(name.to_string());
            }
            Err(e) => return Err(e),
            Ok(meta) => {
                let already_ours = meta.file_type().is_symlink()
                    && fs::read_link(&link).is_ok_and(|to| to == target);
                if !already_ours {
                    outcome.conflicts.push(name.to_string());
                }
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cas-links-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn links_dirs_and_existing_files_and_is_idempotent() {
        let root = scratch("basic");
        let (source, profile) = (root.join("claude"), root.join("acct"));
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("settings.json"), "{}").unwrap();

        let first = link_shared(&source, &profile).unwrap();
        assert!(first.linked.contains(&"projects".to_string()));
        assert!(first.linked.contains(&"settings.json".to_string()));
        assert!(!first.linked.contains(&"CLAUDE.md".to_string()), "missing files are skipped");
        assert!(first.conflicts.is_empty());

        // A session written through one account is visible through the shared folder.
        fs::write(profile.join("projects").join("s.jsonl"), "x").unwrap();
        assert!(source.join("projects").join("s.jsonl").exists());

        // A file that appears later is linked on the next call; nothing else changes.
        fs::write(source.join("CLAUDE.md"), "hi").unwrap();
        let second = link_shared(&source, &profile).unwrap();
        assert_eq!(second.linked, ["CLAUDE.md"]);
        assert!(second.conflicts.is_empty());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_data_in_the_account_folder_is_left_alone() {
        let root = scratch("conflict");
        let (source, profile) = (root.join("claude"), root.join("acct"));
        fs::create_dir_all(profile.join("projects")).unwrap();
        fs::write(profile.join("projects").join("keep.jsonl"), "data").unwrap();

        let outcome = link_shared(&source, &profile).unwrap();
        assert_eq!(outcome.conflicts, ["projects"]);
        assert!(profile.join("projects").join("keep.jsonl").exists());

        fs::remove_dir_all(root).unwrap();
    }
}
