//! `PowerShell/IncrementVersion.ps1 -SkipIncremented`, as Publish.ps1 runs it, run again before
//! a commit increments nothing twice: a crate new since the last commit (its manifest not in it)
//! is left at the version it was written with, which is what it's first published as, rather
//! than incremented on every run (2026-12-03). Run in a workspace of its own in a temporary
//! folder; it needs pwsh, git and cargo, and fails without them.

use std::path::{Path, PathBuf};
use std::process::Command;

fn run(dir: &Path, program: &str, args: &[&str]) -> bool {
    // (Never another repository's: git run from a hook would otherwise use the one running it)
    Command::new(program).args(args).current_dir(dir).env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE").output().is_ok_and(|o| o.status.success())
}

/// The check's folder in the temporary folder, removed when dropped (when the check fails too).
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn version(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().find_map(|l| l.strip_prefix("version = \"")).map(|v| v.trim_end_matches('"').to_string()).unwrap()
}

#[test]
fn a_crate_new_since_the_last_commit_is_never_incremented_again_on_a_rerun() {
    for (program, arg) in [("pwsh", "-Version"), ("git", "--version"), ("cargo", "--version")] {
        assert!(run(Path::new("."), program, &[arg]), "{program} is installed (an end-to-end test needs it)");
    }
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder = Folder(std::env::temp_dir().join(format!("fabric-ui-increment-{}-{n}", std::process::id())));
    let _ = std::fs::remove_dir_all(&folder.0);
    let dir = folder.0.join("workspace");
    std::fs::create_dir_all(dir.join("PowerShell")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../PowerShell/IncrementVersion.ps1"), dir.join("PowerShell/IncrementVersion.ps1")).unwrap();
    let root = |members: &str| format!("[package]\nname = \"fabric_ui\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\nmembers = [{members}]\n\n[workspace.dependencies]\n");
    std::fs::write(dir.join("Cargo.toml"), root("\".\"")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    // The commit is made with no settings of this computer's (signing, hooks, templates): only the check's own
    let no_settings = folder.0.join("gitconfig");
    std::fs::write(&no_settings, "").unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).current_dir(&dir);
        git.env("GIT_CONFIG_GLOBAL", &no_settings).env("GIT_CONFIG_NOSYSTEM", "1").env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE");
        let made = git.output();
        assert!(made.is_ok_and(|o| o.status.success()), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "start"]);
    // A crate added since, not committed
    std::fs::create_dir_all(dir.join("FabricNew/src")).unwrap();
    std::fs::write(dir.join("FabricNew/Cargo.toml"), "[package]\nname = \"fabric_new\"\nversion = \"0.1.0\"\nedition = \"2024\"\n").unwrap();
    std::fs::write(dir.join("FabricNew/src/lib.rs"), "").unwrap();
    std::fs::write(dir.join("Cargo.toml"), root("\".\", \"FabricNew\"")).unwrap();
    // (And the script reads the commit with the same: none of this computer's)
    let increment = || {
        let out = Command::new("pwsh").args(["-NoProfile", "-File", "PowerShell/IncrementVersion.ps1", "-Crates", "fabric_ui,fabric_new", "-SkipIncremented"]).current_dir(&dir).env("GIT_CONFIG_GLOBAL", &no_settings).env("GIT_CONFIG_NOSYSTEM", "1").env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    increment();
    increment();
    let (root_version, new_version) = (version(&dir.join("Cargo.toml")), version(&dir.join("FabricNew/Cargo.toml")));
    assert_eq!(root_version, "0.1.1", "a crate in the last commit is incremented once");
    assert_eq!(new_version, "0.1.0", "a new crate is left at its first version");
}
