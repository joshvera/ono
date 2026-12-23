use ono_harnesses::{event::Harness, install::InstallError, trust::TrustedWorkspace};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

/// A made-up person's home, with a repository that they trust and one that they do not.
struct Fixture {
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    trusted: PathBuf,
    untrusted: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "ono-trust-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        // The system's temporary directory can itself be behind a link.
        let root = root.canonicalize().unwrap();
        let fixture = Self {
            home: root.join("home"),
            config: root.join("config"),
            trusted: root.join("github/trusted"),
            untrusted: root.join("github/untrusted"),
            root,
        };
        fs::create_dir(&fixture.home).unwrap();
        fs::create_dir(&fixture.config).unwrap();
        for repository in [&fixture.trusted, &fixture.untrusted] {
            fs::create_dir_all(repository).unwrap();
            fixture.git(repository, &["init", "--quiet"]);
            let commit = ["commit", "--quiet", "--allow-empty", "--message", "first"];
            fixture.git(repository, &commit);
        }
        fixture
    }

    fn git(&self, repository: &Path, args: &[&str]) {
        let output = Command::new("git")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &self.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .arg("-C")
            .arg(repository)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    /// A linked worktree, as `git worktree` and `git twig` make them.
    fn worktree(&self, repository: &Path, at: &str) -> PathBuf {
        let folder = self.root.join(at);
        let args = ["worktree", "add", "--quiet", "--detach"];
        self.git(
            repository,
            &[&args[..], &[folder.to_str().unwrap()]].concat(),
        );
        folder
    }

    fn folder(&self, at: &str) -> PathBuf {
        let folder = self.root.join(at);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn find(&self, folder: &Path) -> Option<TrustedWorkspace> {
        TrustedWorkspace::find(std::slice::from_ref(&self.trusted), folder).unwrap()
    }

    fn trusts(&self, folder: &Path) -> bool {
        self.find(folder).is_some()
    }

    /// Marks the trusted repository and says which file changed.
    fn accept(&self, harness: Harness, config: &Path) -> Result<Option<PathBuf>, InstallError> {
        let workspace = self.find(&self.trusted).unwrap();
        workspace.accept(harness, config, &self.home)
    }

    fn write(&self, file: &str, text: &str) -> PathBuf {
        let path = self.config.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn read(path: &Path) -> Value {
    serde_json::from_str(&text(path)).unwrap()
}

const AGY: &str = ".gemini/antigravity-cli/settings.json";

// ─── Which folders ───────────────────────────────────────────────────────────

#[test]
fn a_root_and_everything_in_it_are_trusted() {
    let fixture = Fixture::new();
    let nested = fixture.worktree(&fixture.trusted, "github/trusted/.worktrees/a");
    let deeper = fixture.folder("github/trusted/.worktrees/a/src");
    for folder in [&fixture.trusted, &nested, &deeper] {
        assert_eq!(fixture.find(folder).unwrap().path(), folder);
    }
}

#[test]
fn a_linked_worktree_outside_the_root_is_trusted() {
    let fixture = Fixture::new();
    let sibling = fixture.worktree(&fixture.trusted, "github/trusted-feature");
    let elsewhere = fixture.worktree(&fixture.trusted, "elsewhere/it's a $(worktree)");
    let within = fixture.folder("github/trusted-feature/src");
    for folder in [&sibling, &elsewhere, &within] {
        assert!(fixture.trusts(folder), "{}", folder.display());
    }
}

#[test]
fn a_worktree_with_relative_links_is_trusted() {
    let fixture = Fixture::new();
    let sibling = fixture.worktree(&fixture.trusted, "github/sibling");
    // What Git writes with `worktree.useRelativePaths`, which old versions do not have.
    fs::write(
        sibling.join(".git"),
        "gitdir: ../trusted/.git/worktrees/sibling\n",
    )
    .unwrap();
    fs::write(
        fixture.trusted.join(".git/worktrees/sibling/gitdir"),
        "../../../../sibling/.git\n",
    )
    .unwrap();
    assert!(fixture.trusts(&sibling));
}

#[test]
fn a_worktree_of_a_repository_that_keeps_its_git_directory_elsewhere_is_trusted() {
    let fixture = Fixture::new();
    let git = fixture.root.join("store.git");
    fs::rename(fixture.trusted.join(".git"), &git).unwrap();
    symlink(&git, fixture.trusted.join(".git")).unwrap();
    let sibling = fixture.worktree(&fixture.trusted, "github/sibling");
    assert!(fixture.trusts(&sibling));
}

#[test]
fn another_repository_is_not_trusted() {
    let fixture = Fixture::new();
    let worktree = fixture.worktree(&fixture.untrusted, "github/untrusted-feature");
    let parent = fixture.folder("github");
    // The name starts the same, but it is no folder in the root.
    let similar = fixture.folder("github/trusted-not");
    for folder in [&fixture.untrusted, &worktree, &parent, &similar] {
        assert!(!fixture.trusts(folder), "{}", folder.display());
    }
}

#[test]
fn a_repository_inside_a_linked_worktree_is_one_of_its_own() {
    let fixture = Fixture::new();
    let sibling = fixture.worktree(&fixture.trusted, "github/sibling");
    let inner = fixture.folder("github/sibling/vendor/inner");
    assert!(fixture.trusts(&inner));
    fixture.git(&inner, &["init", "--quiet"]);
    assert!(!fixture.trusts(&inner));
    assert!(fixture.trusts(&sibling));
}

#[test]
fn a_link_out_of_the_root_is_not_trusted() {
    let fixture = Fixture::new();
    let link = fixture.trusted.join("link");
    symlink(&fixture.untrusted, &link).unwrap();
    assert!(!fixture.trusts(&link));
    assert!(!fixture.trusts(&fixture.trusted.join("../untrusted")));
    // The other way around the real folder is a trusted one.
    let alias = fixture.untrusted.join("alias");
    symlink(&fixture.trusted, &alias).unwrap();
    assert_eq!(fixture.find(&alias).unwrap().path(), fixture.trusted);
}

#[test]
fn a_folder_cannot_claim_to_be_a_worktree() {
    let fixture = Fixture::new();
    let real = fixture.worktree(&fixture.trusted, "github/real");
    let common = fixture.trusted.join(".git");
    let evil = fixture.folder("evil");
    let git = evil.join(".git");

    // It names the registration of a worktree somewhere else.
    fs::copy(real.join(".git"), &git).unwrap();
    assert!(!fixture.trusts(&evil), "a copied .git file");

    fs::remove_file(&git).unwrap();
    symlink(real.join(".git"), &git).unwrap();
    assert!(!fixture.trusts(&evil), "a link to a real .git file");

    // It names the repository itself.
    fs::remove_file(&git).unwrap();
    fs::write(&git, format!("gitdir: {}\n", common.display())).unwrap();
    assert!(
        !fixture.trusts(&evil),
        "a .git file for the main repository"
    );

    // It brings a registration of its own, which says whatever it likes.
    let forged = fixture.folder("evil/worktrees/evil");
    fs::write(&git, format!("gitdir: {}\n", forged.display())).unwrap();
    fs::write(forged.join("gitdir"), format!("{}\n", git.display())).unwrap();
    fs::write(forged.join("commondir"), format!("{}\n", common.display())).unwrap();
    assert!(!fixture.trusts(&evil), "a forged registration");

    fs::write(&git, "not a pointer").unwrap();
    assert!(!fixture.trusts(&evil), "nonsense");
    assert!(fixture.trusts(&real));
}

#[test]
fn files_in_the_repository_cannot_register_a_worktree() {
    let fixture = Fixture::new();
    let evil = fixture.folder("evil");
    // Such files can come with a branch. Git tracks no path with `.git` in it.
    for at in ["fixtures/x/worktrees/e", "worktrees/e"] {
        let forged = fixture.trusted.join(at);
        fs::create_dir_all(&forged).unwrap();
        fs::write(forged.join("commondir"), "../..\n").unwrap();
        fs::write(
            forged.join("gitdir"),
            format!("{}\n", evil.join(".git").display()),
        )
        .unwrap();
        fs::write(evil.join(".git"), format!("gitdir: {}\n", forged.display())).unwrap();
        assert!(!fixture.trusts(&evil), "{at}");
    }
}

#[test]
fn a_worktree_of_a_repository_deeper_in_the_root_is_trusted() {
    let fixture = Fixture::new();
    let inner = fixture.folder("github/trusted/vendor/inner");
    fixture.git(&inner, &["init", "--quiet"]);
    let commit = ["commit", "--quiet", "--allow-empty", "--message", "first"];
    fixture.git(&inner, &commit);
    let sibling = fixture.worktree(&inner, "github/sibling");
    assert!(fixture.trusts(&sibling));
}

#[test]
fn a_pipe_in_the_place_of_a_git_file_holds_nothing_up() {
    let fixture = Fixture::new();
    let folder = fixture.folder("piped");
    let made = Command::new("mkfifo").arg(folder.join(".git")).status();
    assert!(made.unwrap().success());
    let (done, answer) = std::sync::mpsc::channel();
    let roots = [fixture.trusted.clone()];
    std::thread::spawn(move || done.send(TrustedWorkspace::find(&roots, &folder).unwrap()));
    let limit = std::time::Duration::from_secs(10);
    assert_eq!(answer.recv_timeout(limit).expect("it reads the pipe"), None);
}

#[test]
fn a_root_that_is_gone_or_not_absolute_covers_nothing() {
    let fixture = Fixture::new();
    let gone = fixture.root.join("gone");
    // `.` would be whatever folder onod runs in.
    let roots = [gone, PathBuf::from("."), PathBuf::new()];
    let here = std::env::current_dir().unwrap();
    for folder in [&fixture.trusted, &here] {
        assert_eq!(TrustedWorkspace::find(&roots, folder).unwrap(), None);
    }
    assert_eq!(TrustedWorkspace::find(&[], &here).unwrap(), None);
}

// ─── What is written ─────────────────────────────────────────────────────────

#[test]
fn a_fresh_configuration_gets_a_private_file_and_a_second_launch_changes_nothing() {
    let fixture = Fixture::new();
    for (harness, file) in [
        (Harness::Claude, ".claude.json"),
        (Harness::Codex, "config.toml"),
        (Harness::Agy, AGY),
    ] {
        let path = fixture.config.join(file);
        let changed = fixture.accept(harness, &fixture.config).unwrap();
        assert_eq!(changed.as_ref(), Some(&path));
        let first = text(&path);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
        let again = fixture.accept(harness, &fixture.config).unwrap();
        assert_eq!(again, None);
        assert_eq!(text(&path), first);
    }
    let none = fixture.accept(Harness::Pi, &fixture.config).unwrap();
    assert_eq!(none, None);
    assert!(!fixture.config.join(".pi").exists());
    assert_eq!(fs::read_dir(&fixture.home).unwrap().count(), 0);
}

#[test]
fn claude_keeps_its_other_settings_and_projects() {
    let fixture = Fixture::new();
    let folder = fixture.trusted.to_str().unwrap();
    let mut settings = json!({
        "numStartups": 7,
        "lastCost": 0.12345678901234568,
        "projects": {
            "/other": {"hasTrustDialogAccepted": false, "allowedTools": ["Bash"]},
            folder: {"allowedTools": ["Read"], "hasTrustDialogAccepted": false},
        },
        "userID": "u",
    });
    let path = fixture.write(".claude.json", &settings.to_string());
    fixture.accept(Harness::Claude, &fixture.config).unwrap();
    settings["projects"][folder]["hasTrustDialogAccepted"] = json!(true);
    assert_eq!(read(&path), settings);
    // Also in the same order.
    assert_eq!(read(&path).to_string(), settings.to_string());
}

#[test]
fn claudes_default_directory_has_its_file_beside_it() {
    let fixture = Fixture::new();
    let default = fixture.home.join(".claude");
    fs::create_dir(&default).unwrap();
    let alias = fixture.root.join("alias");
    symlink(&default, &alias).unwrap();
    let beside = fixture.home.join(".claude.json");
    let folder = fixture.trusted.to_str().unwrap();
    for config in [&default, &alias] {
        fs::write(&beside, r#"{"userID": "u"}"#).unwrap();
        // A configuration of its own leaves the default one alone.
        fixture.accept(Harness::Claude, &fixture.config).unwrap();
        assert_eq!(text(&beside), r#"{"userID": "u"}"#);

        let changed = fixture.accept(Harness::Claude, config).unwrap();
        assert_eq!(changed.as_ref(), Some(&beside));
        assert_eq!(
            read(&beside),
            json!({"userID": "u", "projects": {folder: {"hasTrustDialogAccepted": true}}})
        );
        assert!(!default.join(".claude.json").exists());
    }
}

#[test]
fn agy_keeps_its_other_settings_and_folders() {
    let fixture = Fixture::new();
    let folder = fixture.trusted.to_str().unwrap();
    let path = fixture.write(
        AGY,
        &json!({"trustedWorkspaces": ["/other"], "modelProvider": "gemini"}).to_string(),
    );
    fixture.accept(Harness::Agy, &fixture.config).unwrap();
    assert_eq!(
        read(&path).to_string(),
        json!({"trustedWorkspaces": ["/other", folder], "modelProvider": "gemini"}).to_string()
    );
}

#[test]
fn codex_gets_a_table_at_the_end_and_the_rest_stays_as_it_was() {
    let fixture = Fixture::new();
    let folder = fixture.trusted.display();
    let entry = format!("[projects.\"{folder}\"]\ntrust_level = \"trusted\"\n");
    for (before, gap) in [
        ("", ""),
        ("model = \"m\" # mine\n", "\n"),
        ("model = \"m\"", "\n\n"),
        ("[projects.\"/other\"]\ntrust_level = \"untrusted\"\n", "\n"),
        (
            "[projects]\n\"/other\" = { trust_level = \"trusted\" }\n",
            "\n",
        ),
        // The folder is a value here, and in a comment.
        (
            &format!("[sandbox]\nroots = [\n  \"{folder}\",\n]\n#[projects.\"{folder}\"]\n"),
            "\n",
        ),
    ] {
        let path = fixture.write("config.toml", before);
        fixture.accept(Harness::Codex, &fixture.config).unwrap();
        assert_eq!(text(&path), format!("{before}{gap}{entry}"));
    }
}

#[test]
fn an_answer_that_codex_has_is_never_changed() {
    let fixture = Fixture::new();
    let folder = fixture.trusted.to_str().unwrap();
    // The same path, spelled with an escape.
    let escaped = folder.replace('g', concat!("\\", "u0067"));
    assert_ne!(escaped, folder);
    for before in [
        format!("[projects.\"{folder}\"]\ntrust_level = \"untrusted\"\n"),
        format!("\u{feff}[projects.\"{folder}\"]\ntrust_level = \"untrusted\"\n"),
        format!("[projects.\"{folder}\"]\r\ntrust_level = \"untrusted\"\r\n"),
        format!("  [ projects . '{folder}' ] # no\ntrust_level = \"untrusted\"\n"),
        format!("[\"projects\".\"{escaped}\"]\ntrust_level = \"untrusted\"\n"),
        format!("[projects.\"{folder}\".more]\nx = 1\n"),
        format!("[projects]\n\"{folder}\" = {{ trust_level = \"untrusted\" }}\n"),
        format!("[projects]\n\"{folder}\".trust_level = \"untrusted\"\n"),
    ] {
        let path = fixture.write("config.toml", &before);
        let changed = fixture.accept(Harness::Codex, &fixture.config).unwrap();
        assert_eq!(changed, None, "{before}");
        assert_eq!(text(&path), before);
    }
}

/// Codex applies the answer for a repository to all of its folders and worktrees, but
/// one for the folder itself wins.
#[test]
fn an_answer_that_codex_has_for_the_repository_is_not_overruled() {
    let fixture = Fixture::new();
    let nested = fixture.worktree(&fixture.trusted, "github/trusted/.worktrees/a");
    let sibling = fixture.worktree(&fixture.trusted, "github/sibling");
    let within = fixture.folder("github/sibling/src");
    let alias = fixture.root.join("alias");
    symlink(&fixture.trusted, &alias).unwrap();
    let accept = |folder: &Path| {
        let workspace = fixture.find(folder).unwrap();
        workspace.accept(Harness::Codex, &fixture.config, &fixture.home)
    };
    for answered in [&fixture.trusted, &alias] {
        let before = format!(
            "[projects.\"{}\"]\ntrust_level = \"untrusted\"\n",
            answered.display()
        );
        let path = fixture.write("config.toml", &before);
        for folder in [&nested, &sibling, &within] {
            assert_eq!(accept(folder).unwrap(), None, "{}", folder.display());
            assert_eq!(text(&path), before);
        }
    }
    // One for the worktree is also for the folders in it, and for no other worktree.
    let before = format!(
        "[projects.\"{}\"]\ntrust_level = \"untrusted\"\n",
        sibling.display()
    );
    fixture.write("config.toml", &before);
    assert_eq!(accept(&within).unwrap(), None);
    assert!(accept(&nested).unwrap().is_some());
}

#[test]
fn an_answer_for_a_repository_that_keeps_its_git_directory_elsewhere_counts_too() {
    let fixture = Fixture::new();
    let git = fixture.root.join("stores/trusted.git");
    fs::create_dir(git.parent().unwrap()).unwrap();
    fs::rename(fixture.trusted.join(".git"), &git).unwrap();
    symlink(&git, fixture.trusted.join(".git")).unwrap();
    let sibling = fixture.worktree(&fixture.trusted, "github/sibling");
    let before = format!(
        "[projects.\"{}\"]\ntrust_level = \"untrusted\"\n",
        fixture.trusted.display()
    );
    let path = fixture.write("config.toml", &before);
    let workspace = fixture.find(&sibling).unwrap();
    let changed = workspace.accept(Harness::Codex, &fixture.config, &fixture.home);
    assert_eq!(changed.unwrap(), None);
    assert_eq!(text(&path), before);
}

#[test]
fn a_name_that_would_need_escapes_is_left_to_the_harness() {
    let fixture = Fixture::new();
    let folder = fixture.folder("github/trusted/two\nlines");
    let workspace = fixture.find(&folder).unwrap();
    for harness in [Harness::Claude, Harness::Codex, Harness::Agy] {
        let result = workspace.accept(harness, &fixture.config, &fixture.home);
        assert!(matches!(result, Err(InstallError::Unexpected { .. })));
    }
    assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), 0);
}

#[test]
fn a_file_that_is_not_understood_is_left_alone() {
    let fixture = Fixture::new();
    let folder = fixture.trusted.to_str().unwrap();
    let project = json!({"projects": {folder: "yes"}}).to_string();
    for (harness, file, before) in [
        (Harness::Claude, ".claude.json", "{ not json"),
        (Harness::Claude, ".claude.json", "[]"),
        (Harness::Claude, ".claude.json", r#"{"projects": []}"#),
        (Harness::Claude, ".claude.json", &project),
        (Harness::Agy, AGY, "// a comment\n{}"),
        (Harness::Agy, AGY, r#"{"trustedWorkspaces": "all"}"#),
        // A table at the end would make each of these invalid, or could.
        (Harness::Codex, "config.toml", "projects = {}\n"),
        (
            Harness::Codex,
            "config.toml",
            "projects.\"/x\".trust_level = \"trusted\"\n",
        ),
        (Harness::Codex, "config.toml", "[[projects]]\n"),
        // Escapes that JSON does not have. They can spell the folder or `projects`.
        (Harness::Codex, "config.toml", "[projects.\"/\\e\"]\n"),
        (Harness::Codex, "config.toml", "[\"\\x70rojects\".\"/x\"]\n"),
        (Harness::Codex, "config.toml", "\"\\x70rojects\" = {}\n"),
        (
            Harness::Codex,
            "config.toml",
            "[projects]\n\"/\\x78\" = {}\n",
        ),
        (Harness::Codex, "config.toml", "\u{feff}projects = {}\n"),
    ] {
        let path = fixture.write(file, before);
        let error = fixture.accept(harness, &fixture.config).unwrap_err();
        assert!(
            matches!(error, InstallError::Unexpected { .. }),
            "{before}: {error}"
        );
        assert!(error.to_string().contains(file), "{error}");
        assert_eq!(text(&path), before);
        let mut left = fs::read_dir(path.parent().unwrap()).unwrap().flatten();
        assert!(left.all(|e| !e.file_name().to_string_lossy().ends_with(".ono-tmp")));
    }
}

#[test]
fn a_linked_settings_file_stays_a_link() {
    let fixture = Fixture::new();
    let real = fixture.root.join("dotfiles.json");
    fs::write(&real, "{}").unwrap();
    let link = fixture.config.join(".claude.json");
    symlink(&real, &link).unwrap();
    fixture.accept(Harness::Claude, &fixture.config).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(read(&real)["projects"].is_object());
}

#[test]
fn a_relative_configuration_directory_is_refused() {
    let fixture = Fixture::new();
    for harness in [Harness::Claude, Harness::Codex, Harness::Agy] {
        assert!(matches!(
            fixture.accept(harness, Path::new("config")),
            Err(InstallError::ConfigDirNotAbsolute(_))
        ));
    }
}
