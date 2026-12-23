//! `ono link`: which worker this machine belongs to, with an administrator's word
//! that a person wants it so.
use crate::{Outcome, args::Args, config::State};
use onod::worker::link::{Approval, Approvals, HostName, Link, Token, WorkerUrl};
use std::{
    io::{IsTerminal, Read},
    path::Path,
    process::{Command, ExitCode},
};

const USAGE: &str = "\
usage: ono link --worker URL --host NAME [--no-sudo]   with the token on stdin
       ono link --remove

Links this machine to an ono-worker. onod connects on its own from then on, and
`ono daemon status` says how that goes. `pnpm --filter ono-worker token ACCOUNT
host NAME` prints a token, which can be piped into this.

Asks for an administrator's password, since an agent could run this too. Only the
worker's address, the host's name and the token's hash are written as root. onod
connects nowhere else.

  --no-sudo   store the link and print the command that approves it

Agents that the worker opens get the PATH of the shell that this is run in.";

/// Runs as root, and nothing else does: no file that an agent could replace. Its
/// arguments are a directory, a file's name and what goes into the file.
const APPROVE: &str = r#"umask 022 && /bin/mkdir -p "$1" && if [ -L "$1" ] || [ ! -O "$1" ] || [ -n "$(/usr/bin/find "$1" -prune \( -perm -020 -o -perm -002 \))" ]; then echo "$1 is not a directory that only an administrator can write to" >&2; exit 1; fi && new=$(/usr/bin/mktemp "$1/.new.XXXXXX") && printf '%s\n' "$3" >"$new" && /bin/chmod 644 "$new" && /bin/mv -f "$new" "$1/$2""#;

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    if args.flag("--remove") {
        args.done()?;
        let removed = Link::remove(&state.0).map_err(|e| e.to_string())?;
        println!(
            "{}",
            if removed {
                "removed the link"
            } else {
                "there was no link"
            }
        );
        return Ok(ExitCode::SUCCESS);
    }
    let worker = args.option("--worker")?.ok_or(USAGE)?;
    let host = args.option("--host")?.ok_or(USAGE)?;
    let no_sudo = args.flag("--no-sudo");
    args.done()?;
    let link = Link {
        worker: WorkerUrl::try_from(worker)?,
        host: HostName::try_from(host)?,
        token: token()?,
    };
    let approvals = Approvals::of_this_machine();
    let approve = approval(&link, approvals.file())?;
    if !no_sudo && !approvals.allow(&link) {
        println!("Linking this machine to {} as {}.", link.worker, link.host);
        // `-k` asks for the password even if somebody gave it a minute ago.
        let status = Command::new("/usr/bin/sudo")
            .arg("-k")
            .args(&approve)
            .status();
        let done = status.map_err(|e| format!("sudo: {e}"))?.success();
        if !done || !approvals.allow(&link) {
            return Err("no administrator approved it, so nothing was changed".into());
        }
    }
    let mut config = state.load()?;
    config.path = std::env::var("PATH").ok();
    link.save(&state.0)
        .map_err(|e| format!("{}: {e}", state.0.display()))?;
    state.save(&config)?;
    if no_sudo && !approvals.allow(&link) {
        println!("Stored. onod uses the link once an administrator has run this:\n");
        let words: Vec<_> = approve.iter().map(|word| quoted(word)).collect();
        println!("sudo -k {}", words.join(" "));
    } else {
        println!("Linked. `ono daemon status` says whether onod is connected.");
    }
    Ok(ExitCode::SUCCESS)
}

/// Not an argument or a variable, which other programs of this user could see.
fn token() -> Result<Token, String> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err("pipe the token into `ono link`, so that no screen or history has it".into());
    }
    let mut text = String::new();
    stdin
        .read_to_string(&mut text)
        .map_err(|_| "the token on stdin cannot be read")?;
    Token::try_from(text.trim().to_owned())
}

/// The command that writes the approval down, for `sudo`.
fn approval(link: &Link, file: &Path) -> Result<[String; 7], String> {
    let text = serde_json::to_string(&Approval::from(link)).map_err(|e| e.to_string())?;
    let part = |part: Option<&std::ffi::OsStr>| {
        part.and_then(|p| p.to_str())
            .map(str::to_owned)
            .ok_or("the approval has no usable place")
    };
    Ok([
        "/bin/sh".into(),
        "-c".into(),
        APPROVE.into(),
        "ono-link".into(),
        part(file.parent().map(Path::as_os_str))?,
        part(file.file_name())?,
        text,
    ])
}

fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.into();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    #[test]
    fn the_command_for_an_administrator_writes_an_approval_that_onod_accepts() {
        let root = std::env::temp_dir().join(format!("ono-approve-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("it's here/501.json");
        // Run as this user, who then has to be the owner.
        let approvals = Approvals::at(file.clone(), fs::metadata(&root).unwrap().uid());
        let link = |host: &str| Link {
            worker: WorkerUrl::try_from("https://ono.test".to_owned()).unwrap(),
            host: HostName::try_from(host.to_owned()).unwrap(),
            token: Token::try_from("t".repeat(43)).unwrap(),
        };
        for host in ["mac", "linux"] {
            let link = link(host);
            assert!(!approvals.allow(&link));
            // As a person pastes it.
            let words = approval(&link, &file).unwrap();
            let line: Vec<_> = words.iter().map(|word| quoted(word)).collect();
            let status = Command::new("/bin/sh")
                .arg("-c")
                .arg(line.join(" "))
                .status();
            assert!(status.unwrap().success());
            assert!(approvals.allow(&link));
        }
        // Not into a directory where others could replace it.
        let directory = file.parent().unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(directory, &alias).unwrap();
        let open = root.join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o775)).unwrap();
        for bad in [&alias, &open] {
            let [program, args @ ..] = approval(&link("mac"), &bad.join("new.json")).unwrap();
            let output = Command::new(program).args(args).output().unwrap();
            let said = String::from_utf8(output.stderr).unwrap();
            assert!(
                !output.status.success() && said.contains("only an administrator"),
                "{said}"
            );
            assert!(!bad.join("new.json").exists());
        }
        let left = fs::read_dir(file.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1);
        fs::remove_dir_all(root).unwrap();
    }
}
