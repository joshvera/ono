//! host-watch as it is, on a machine that is made up, for the tests. The arguments are the configuration, the state
//! directory and how the machine is at first. Lines on stdin change it later:
//! `free 58`, `swap 40`, `pressure critical`, `rex bad`, `programs hang`, `disk hang`. What would be a notification goes to stdout.

use host_watch::GIB;
use host_watch::config::Config;
use host_watch::machine::{Machine, Programs};
use host_watch::ono::Client;
use host_watch::programs::{About, Name, Pass};
use host_watch::rule::Pressure;
use host_watch::watch::{Parts, run};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct State {
    free: u64,
    swap: u64,
    pressure: Pressure,
    rex: String,
    programs: String,
    disk: String,
}

#[derive(Clone)]
struct MadeUp(Arc<Mutex<State>>);

impl MadeUp {
    fn read<T>(&self, of: impl FnOnce(&State) -> T) -> T {
        of(&self.0.lock().unwrap())
    }

    fn change(&self, line: &str) {
        let (what, value) = line.split_once(' ').unwrap();
        let mut state = self.0.lock().unwrap();
        match what {
            "free" => state.free = value.parse::<u64>().unwrap() * GIB,
            "swap" => state.swap = value.parse::<u64>().unwrap() * GIB,
            "pressure" => {
                state.pressure = if value == "critical" {
                    Pressure::Critical
                } else {
                    Pressure::Normal
                }
            }
            "rex" => value.clone_into(&mut state.rex),
            "programs" => value.clone_into(&mut state.programs),
            "disk" => value.clone_into(&mut state.disk),
            _ => panic!("{line}"),
        }
    }

    /// Like a call of the kernel that does not come back.
    fn hangs_while(&self, is_so: impl Fn(&State) -> bool) {
        while self.read(&is_so) {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Machine for MadeUp {
    fn swap_used(&mut self) -> io::Result<u64> {
        Ok(self.read(|state| state.swap))
    }
    fn pressure(&mut self) -> io::Result<Pressure> {
        Ok(self.read(|state| state.pressure))
    }
    fn free_disk(&mut self) -> io::Result<u64> {
        self.hangs_while(|state| state.disk == "hang");
        Ok(self.read(|state| state.free))
    }
    fn memory_used(&mut self) -> io::Result<u64> {
        Ok(100 * GIB)
    }
}

impl Programs for MadeUp {
    fn pass(&mut self) -> io::Result<Pass> {
        self.hangs_while(|state| state.programs == "hang");
        Ok(Pass {
            sizes: vec![(4_242, 61 * GIB), (4_243, GIB)],
            unreadable: 1,
        })
    }
    fn about(&mut self, pid: i32) -> Option<About> {
        let (name, parent) = if pid == 4_242 {
            ("lean", 4_243)
        } else {
            ("claude", 1)
        };
        Some(About {
            name: Name::clean(name.as_bytes()),
            parent,
            folder: Some(PathBuf::from("/code/alpha/src")),
        })
    }
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (config, folder) = (args.next().unwrap(), args.next().unwrap());
    let config = Config::read(Path::new(&config)).map_err(io::Error::other)?;
    let state = State {
        free: 500 * GIB,
        swap: 0,
        pressure: Pressure::Normal,
        rex: "good".to_owned(),
        programs: "good".to_owned(),
        disk: "good".to_owned(),
    };
    let machine = MadeUp(Arc::new(Mutex::new(state)));
    args.for_each(|line| machine.change(&line));
    let (changed, rex) = (machine.clone(), machine.clone());
    thread::spawn(move || {
        io::stdin()
            .lines()
            .for_each(|line| changed.change(&line.unwrap()))
    });
    let ono = Client::new(
        config.endpoint.clone(),
        config.project_id.clone(),
        config.token_file.clone(),
    );
    let checked = ono.clone();
    let parts = Parts {
        machine: machine.clone(),
        programs: machine,
        ono,
        is_rex_usable: Box::new(move || {
            rex.hangs_while(|state| state.rex == "hang");
            rex.read(|state| state.rex == "good")
        }),
        is_ono_usable: Box::new(move || checked.check()),
        show: Box::new(|text| {
            println!("{text}");
            true
        }),
        check_every: Duration::from_millis(500),
        try_every: Duration::from_millis(500),
    };
    run(&config, Path::new(&folder), parts)
}
