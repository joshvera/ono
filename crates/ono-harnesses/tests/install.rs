use ono_harnesses::{
    event::Harness,
    install::{InstallError, Installer},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

const ONO: &str = "/opt/ono/bin/ono";
const ALL: [Harness; 4] = [Harness::Claude, Harness::Codex, Harness::Agy, Harness::Pi];

/// A made-up person's home and a separate configuration directory.
struct Fixture {
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "ono-install-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        // The system's temporary directory can itself be behind a link.
        let root = root.canonicalize().unwrap();
        let (home, config) = (root.join("home"), root.join("config"));
        fs::create_dir(&home).unwrap();
        fs::create_dir(&config).unwrap();
        Self { root, home, config }
    }

    fn installer(&self) -> Installer {
        self.installer_at(ONO)
    }

    fn installer_at(&self, ono: &str) -> Installer {
        Installer::new(Path::new(ono), &self.home).unwrap()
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

fn read(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn default_dir(harness: Harness, home: &Path) -> PathBuf {
    match harness {
        Harness::Claude => home.join(".claude"),
        Harness::Codex => home.join(".codex"),
        Harness::Agy | Harness::Pi => home.to_owned(),
    }
}

#[test]
fn the_default_directories_are_refused_and_left_alone() {
    for harness in ALL {
        let fixture = Fixture::new();
        let directory = default_dir(harness, &fixture.home);
        for result in [
            fixture.installer().install(harness, &directory),
            fixture.installer().uninstall(harness, &directory),
        ] {
            assert!(matches!(result, Err(InstallError::DefaultDirectory(_))));
        }
        assert_eq!(fs::read_dir(&fixture.home).unwrap().count(), 0);
    }
}

#[test]
fn the_default_directories_are_allowed_when_opted_in() {
    for harness in ALL {
        let fixture = Fixture::new();
        let directory = Installer::default_config_dir(harness, &fixture.home);
        let installer = fixture.installer().allow_default(true);
        let path = installer.install(harness, &directory).unwrap();
        assert!(path.exists());
        installer.uninstall(harness, &directory).unwrap();
    }
}

#[test]
fn a_link_to_a_default_file_or_directory_is_refused() {
    let fixture = Fixture::new();
    let claude = fixture.home.join(".claude");
    fs::create_dir(&claude).unwrap();
    fs::write(claude.join("settings.json"), "{}").unwrap();

    let linked = fixture.root.join("linked");
    symlink(&claude, &linked).unwrap();
    symlink(
        claude.join("settings.json"),
        fixture.config.join("settings.json"),
    )
    .unwrap();
    for directory in [&linked, &fixture.config] {
        assert!(matches!(
            fixture.installer().install(Harness::Claude, directory),
            Err(InstallError::DefaultDirectory(_))
        ));
    }
    assert_eq!(
        fs::read_to_string(claude.join("settings.json")).unwrap(),
        "{}"
    );
}

#[test]
fn a_file_shared_with_a_default_directory_is_refused() {
    let fixture = Fixture::new();
    let shared = fixture.root.join("dotfiles.json");
    fs::write(&shared, "{}").unwrap();
    fs::create_dir(fixture.home.join(".claude")).unwrap();
    symlink(&shared, fixture.home.join(".claude/settings.json")).unwrap();
    symlink(&shared, fixture.config.join("settings.json")).unwrap();
    assert!(matches!(
        fixture
            .installer()
            .install(Harness::Claude, &fixture.config),
        Err(InstallError::DefaultDirectory(_))
    ));
    assert_eq!(fs::read_to_string(&shared).unwrap(), "{}");
}

#[test]
fn only_an_absolute_path_to_ono_is_accepted() {
    for path in ["ono", "bin/ono", "/opt/axo/axod"] {
        assert!(matches!(
            Installer::new(Path::new(path), Path::new("/home/x")),
            Err(InstallError::Executable(_))
        ));
    }
    let fixture = Fixture::new();
    assert!(matches!(
        fixture
            .installer()
            .install(Harness::Claude, Path::new("config")),
        Err(InstallError::ConfigDirNotAbsolute(_))
    ));
}

#[test]
fn claude_and_codex_keep_every_other_setting_and_hook() {
    for (harness, file) in [
        (Harness::Claude, "settings.json"),
        (Harness::Codex, "hooks.json"),
    ] {
        let fixture = Fixture::new();
        // Axo's own entry, a person's, and keys in no particular order.
        let original = json!({
            "theme": "dark",
            "hooks": {
                "Stop": [{ "hooks": [{ "type": "command", "command": "echo user" }] }],
                "SessionStart": [
                    { "hooks": [{ "type": "command", "command": "/a/axod hook claude", "timeout": 300 }] },
                    { "matcher": "startup", "hooks": [{ "type": "command", "command": "echo user" }] }
                ]
            },
            "env": { "B": "1", "A": "2" }
        });
        let path = fixture.write(file, &serde_json::to_string_pretty(&original).unwrap());

        let installer = fixture.installer();
        assert_eq!(installer.install(harness, &fixture.config).unwrap(), path);
        let text = fs::read_to_string(&path).unwrap();
        let installed = read(&path);
        assert_eq!(installed["theme"], original["theme"]);
        assert_eq!(installed["env"], original["env"]);
        let stops = installed["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stops[0], original["hooks"]["Stop"][0]);
        assert_eq!(stops.len(), if harness == Harness::Claude { 2 } else { 1 });
        let groups = installed["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(
            groups[..2],
            original["hooks"]["SessionStart"].as_array().unwrap()[..]
        );
        assert_eq!(groups.len(), 3);
        assert!(text.find("theme") < text.find("env"));
        assert!(text.find("\"B\"") < text.find("\"A\""));

        installer.install(harness, &fixture.config).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "a second install");

        installer.uninstall(harness, &fixture.config).unwrap();
        assert_eq!(read(&path), original);
    }
}

#[test]
fn axo_recognizes_no_ono_command_as_its_own() {
    let fixture = Fixture::new();
    let installer = fixture.installer();
    for harness in [Harness::Claude, Harness::Codex, Harness::Agy] {
        let path = installer.install(harness, &fixture.config).unwrap();
        // The text Axo looks for before it removes a hook.
        assert!(!fs::read_to_string(path).unwrap().contains("hook claude"));
    }
}

#[test]
fn an_update_replaces_the_old_entry_where_it_stands() {
    let fixture = Fixture::new();
    fixture
        .installer_at("/old place/ono")
        .install(Harness::Codex, &fixture.config)
        .unwrap();
    let path = fixture.config.join("hooks.json");
    let mut root = read(&path);
    let user = json!({ "hooks": [{ "type": "command", "command": "echo user" }] });
    let groups = root["hooks"]["SessionStart"].as_array_mut().unwrap();
    groups.push(user.clone());
    // A duplicate, as from an interrupted earlier version.
    groups.push(groups[0].clone());
    fs::write(&path, root.to_string()).unwrap();

    fixture
        .installer()
        .install(Harness::Codex, &fixture.config)
        .unwrap();
    let groups = read(&path)["hooks"]["SessionStart"].clone();
    let groups = groups.as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        groups[0]["hooks"][0]["command"],
        "/opt/ono/bin/ono hook --harness codex --event SessionStart"
    );
    assert_eq!(groups[1], user);
}

#[test]
fn a_persons_handler_in_the_same_group_survives() {
    let fixture = Fixture::new();
    let user = json!({ "type": "command", "command": "echo user" });
    let path = fixture.write(
        "settings.json",
        &json!({ "hooks": { "SessionStart": [{ "hooks": [
            { "type": "command", "command": "/x/ono hook --harness claude --event SessionStart" },
            user
        ] }] } })
        .to_string(),
    );
    fixture
        .installer()
        .uninstall(Harness::Claude, &fixture.config)
        .unwrap();
    assert_eq!(
        read(&path),
        json!({ "hooks": { "SessionStart": [{ "hooks": [user] }] } })
    );
}

#[test]
fn codex_runs_the_tool_hook_only_for_its_question() {
    let fixture = Fixture::new();
    let path = fixture
        .installer()
        .install(Harness::Codex, &fixture.config)
        .unwrap();
    let hooks = read(&path)["hooks"].clone();
    assert_eq!(
        hooks["PreToolUse"][0]["matcher"],
        "request_user_input_async"
    );
    for event in ["PermissionRequest", "SubagentStart", "SubagentStop"] {
        assert_eq!(hooks[event].as_array().unwrap().len(), 1);
    }
}

#[test]
fn agy_keeps_other_hooks_and_gets_none_before_tools() {
    let fixture = Fixture::new();
    let axo = json!({ "enabled": true, "Stop": [{ "command": "/a/axod hook agy" }] });
    let original = json!({ "axo": axo });
    let path = fixture.write(".gemini/config/hooks.json", &original.to_string());
    let installer = fixture.installer();
    installer.install(Harness::Agy, &fixture.config).unwrap();
    let installed = read(&path);
    assert_eq!(installed["axo"], axo);
    let events: Vec<_> = installed["ono"].as_object().unwrap().keys().collect();
    assert_eq!(events, ["enabled", "SessionStart", "PreInvocation", "Stop"]);

    installer.uninstall(Harness::Agy, &fixture.config).unwrap();
    assert_eq!(read(&path), original);
}

#[test]
fn an_entry_of_the_same_name_that_ono_did_not_write_is_left_alone() {
    let fixture = Fixture::new();
    let agy = r#"{"ono":{"Stop":[{"command":"echo user"}]}}"#;
    let agy = (fixture.write(".gemini/config/hooks.json", agy), agy);
    let pi = "export default () => {};";
    let pi = (fixture.write(".pi/agent/extensions/ono.ts", pi), pi);
    for (harness, (path, text)) in [(Harness::Agy, agy), (Harness::Pi, pi)] {
        for result in [
            fixture.installer().install(harness, &fixture.config),
            fixture.installer().uninstall(harness, &fixture.config),
        ] {
            assert!(matches!(result, Err(InstallError::NotOurs(_))));
        }
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
}

#[test]
fn pi_gets_one_extension_that_names_the_program() {
    let fixture = Fixture::new();
    let installer = fixture.installer_at("/a \"b\"/ono");
    let path = installer.install(Harness::Pi, &fixture.config).unwrap();
    assert_eq!(path, fixture.config.join(".pi/agent/extensions/ono.ts"));
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(r#"const ONO = "/a \"b\"/ono";"#));
    installer.install(Harness::Pi, &fixture.config).unwrap();
    installer.uninstall(Harness::Pi, &fixture.config).unwrap();
    assert!(!path.exists());
    installer.uninstall(Harness::Pi, &fixture.config).unwrap();
}

#[test]
fn a_file_that_cannot_be_understood_is_left_alone() {
    for text in [
        "{ not json",
        "[]",
        r#"{"hooks":[]}"#,
        r#"{"hooks":{"SessionStart":{}}}"#,
    ] {
        let fixture = Fixture::new();
        let path = fixture.write("settings.json", text);
        assert!(matches!(
            fixture
                .installer()
                .install(Harness::Claude, &fixture.config),
            Err(InstallError::Unexpected { .. })
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), 1);
    }
}

#[test]
fn a_private_linked_file_stays_both() {
    let fixture = Fixture::new();
    let real = fixture.root.join("real.json");
    fs::write(&real, "{}").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    let link = fixture.config.join("settings.json");
    symlink(&real, &link).unwrap();
    fixture
        .installer()
        .install(Harness::Claude, &fixture.config)
        .unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(read(&real)["hooks"]["SessionStart"].is_array());
}

#[test]
fn another_writers_temporary_file_survives() {
    let fixture = Fixture::new();
    let theirs = fixture.write(
        &format!(".settings.json.{}-0.ono-tmp", std::process::id()),
        "theirs",
    );
    let installed = fixture
        .installer()
        .install(Harness::Claude, &fixture.config);
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs");
    assert!(read(&installed.unwrap())["hooks"]["SessionStart"].is_array());
    assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), 2);
}

#[test]
fn installs_at_the_same_time_never_break_each_other() {
    let fixture = Fixture::new();
    let results: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    fixture
                        .installer()
                        .install(Harness::Claude, &fixture.config)
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    // Losing to another writer is an answer. An I/O error would be a collision.
    for result in &results {
        assert!(
            matches!(result, Ok(_) | Err(InstallError::ChangedMeanwhile(_))),
            "{result:?}"
        );
    }
    assert!(results.iter().any(Result::is_ok));
    let groups = read(&fixture.config.join("settings.json"))["hooks"]["SessionStart"].clone();
    assert_eq!(groups.as_array().unwrap().len(), 1);
    assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), 1);
}

#[test]
fn uninstalling_where_nothing_is_installed_writes_nothing() {
    for harness in ALL {
        let fixture = Fixture::new();
        fixture
            .installer()
            .uninstall(harness, &fixture.config)
            .unwrap();
        assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), 0);
    }
}

#[test]
fn a_path_with_spaces_and_quotes_survives_the_shell() {
    let fixture = Fixture::new();
    let bin = fixture.root.join("it's a place");
    fs::create_dir(&bin).unwrap();
    let ono = bin.join("ono");
    fs::write(&ono, "#!/bin/sh\necho \"$@\"\n").unwrap();
    fs::set_permissions(&ono, fs::Permissions::from_mode(0o755)).unwrap();
    let installer = fixture.installer_at(ono.to_str().unwrap());
    let path = installer.install(Harness::Claude, &fixture.config).unwrap();
    installer.install(Harness::Claude, &fixture.config).unwrap();
    let groups = read(&path)["hooks"]["SessionStart"].clone();
    assert_eq!(groups.as_array().unwrap().len(), 1);
    let command = groups[0]["hooks"][0]["command"].as_str().unwrap();
    let output = std::process::Command::new("sh")
        .args(["-c", command])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "hook --harness claude --event SessionStart\n"
    );
}
