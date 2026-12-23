use std::{
    fs::{self, DirBuilder},
    io,
    os::unix::{fs::DirBuilderExt, net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub struct Server {
    home: PathBuf,
    child: Option<Child>,
    pub socket: PathBuf,
}

impl Server {
    pub fn start() -> Self {
        let home = (0..)
            .map(|n| PathBuf::from(format!("/tmp/ono-rex-{}-{n}", std::process::id())))
            .find(|dir| match DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => true,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
                Err(e) => panic!("creating private server directory: {e}"),
            })
            .unwrap();
        let mut server = Self {
            socket: home.join("control.sock"),
            home,
            child: None,
        };
        let mut cmd = Command::new("rex");
        let child = cmd
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &server.home)
            .env("SHELL", "/bin/sh")
            .current_dir(&server.home)
            .args([
                "server",
                "run",
                "--restore=false",
                "--config",
                "/dev/null",
                "--state-dir",
            ])
            .arg(&server.home)
            .arg("--listen")
            .arg(format!("unix://{}", server.socket.display()))
            .stdin(Stdio::null())
            .stderr(Stdio::from(
                fs::File::create(server.home.join("server.log")).unwrap(),
            ))
            .spawn()
            .unwrap();
        let child = server.child.insert(child);
        let deadline = Instant::now() + Duration::from_secs(5);
        while UnixStream::connect(&server.socket).is_err() {
            assert!(
                child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "isolated Rex failed to start: {}",
                fs::read_to_string(server.home.join("server.log")).unwrap()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = Command::new("/bin/kill")
                    .arg("-TERM")
                    .arg(child.id().to_string())
                    .status();
                let deadline = Instant::now() + Duration::from_secs(3);
                while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}
