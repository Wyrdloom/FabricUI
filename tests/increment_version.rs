//! `PowerShell/IncrementVersion.ps1 -SkipIncremented`, as Publish.ps1 runs it, run again before
//! a commit increments nothing twice: a crate new since the last commit (its manifest not in it)
//! is left at the version it was written with, which is what it's first published as, rather
//! than incremented on every run (2026-12-03). Run in a workspace of its own in a temporary
//! folder; it needs pwsh, git and cargo, and says so and checks nothing without them.

use std::path::Path;
use std::process::Command;

fn run(dir: &Path, program: &str, args: &[&str]) -> bool {
    // (Never another repository's: git run from a hook would otherwise use the one running it)
    Command::new(program).args(args).current_dir(dir).env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE").output().is_ok_and(|o| o.status.success())
}

fn version(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().find_map(|l| l.strip_prefix("version = \"")).map(|v| v.trim_end_matches('"').to_string()).unwrap()
}

#[test]
fn a_crate_new_since_the_last_commit_is_never_incremented_again_on_a_rerun() {
    for (program, arg) in [("pwsh", "-Version"), ("git", "--version"), ("cargo", "--version")] {
        if !run(Path::new("."), program, &[arg]) {
            println!("skipped: {program} isn't installed");
            return;
        }
    }
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fabric-ui-increment-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("PowerShell")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("PowerShell/IncrementVersion.ps1"), dir.join("PowerShell/IncrementVersion.ps1")).unwrap();
    let root = |members: &str| format!("[package]\nname = \"fabric_ui\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\nmembers = [{members}]\n\n[workspace.dependencies]\n");
    std::fs::write(dir.join("Cargo.toml"), root("\".\"")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    let git = |args: &[&str]| assert!(run(&dir, "git", &[&["-c", "user.name=t", "-c", "user.email=t@example.com"], args].concat()), "git {args:?}");
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "start"]);
    // A crate added since, not committed
    std::fs::create_dir_all(dir.join("FabricNew/src")).unwrap();
    std::fs::write(dir.join("FabricNew/Cargo.toml"), "[package]\nname = \"fabric_new\"\nversion = \"0.1.0\"\nedition = \"2024\"\n").unwrap();
    std::fs::write(dir.join("FabricNew/src/lib.rs"), "").unwrap();
    std::fs::write(dir.join("Cargo.toml"), root("\".\", \"FabricNew\"")).unwrap();
    let increment = || {
        let out = Command::new("pwsh").args(["-NoProfile", "-File", "PowerShell/IncrementVersion.ps1", "-Crates", "fabric_ui,fabric_new", "-SkipIncremented"]).current_dir(&dir).env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    increment();
    increment();
    let (root_version, new_version) = (version(&dir.join("Cargo.toml")), version(&dir.join("FabricNew/Cargo.toml")));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(root_version, "0.1.1", "a crate in the last commit is incremented once");
    assert_eq!(new_version, "0.1.0", "a new crate is left at its first version");
}
