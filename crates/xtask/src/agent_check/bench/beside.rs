//! Two runs at the same time in the same folders, and a way to know when a command of one is running.
use std::{
    fs, io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use super::{run_tool, write_launcher, Place, World};
use crate::agent_check::server::Server;

impl World<'_> {
    /// Another run with this scenario's home and settings, in a working folder of its own. The model of this
    /// scenario answers it too, and has its requests.
    pub fn beside(&self, name: &str) -> io::Result<Self> {
        let root = self.bench.root.join(name);
        let folder = |name: &str| {
            let path = root.join(name);
            fs::create_dir_all(&path).map(|()| path)
        };
        let work = folder("work")?;
        run_tool(Command::new("git").args(["init", "-q"]).arg(&work))?;
        let own = &self.place;
        let place = Place {
            launcher: root.join("launch"),
            home: own.home.clone(),
            settings: own.settings.clone(),
            work,
            extra: folder("extra")?,
            log: folder("log")?,
            temp: tempfile::tempdir_in(&self.bench.temp)?.keep(),
            server_url: own.server_url.clone(),
        };
        write_launcher(&place, &self.bench.binary, None)?;
        Ok(Self {
            bench: self.bench,
            name: name.into(),
            place,
            server: Server::start(self.bench.agent, Vec::new())?,
            home_before: self.home_before.clone(),
        })
    }

    pub fn program(&self) -> &Path {
        self.bench.program()
    }

    /// From now on, runs of this scenario start this program in place of the CLI. It has to start the CLI.
    pub fn start_through(&self, program: &Path) -> Result<(), String> {
        write_launcher(&self.place, program, None)
            .map_err(|error| format!("write the launcher: {error}"))
    }
}

/// A command that reads it waits until it is opened. Reading is allowed at every safety level.
pub struct Gate {
    file: PathBuf,
}

/// The command waits as long as this is there.
pub struct Waiting {
    _writer: fs::File,
}

impl Gate {
    pub fn new(file: PathBuf) -> io::Result<Self> {
        run_tool(Command::new("mkfifo").arg(&file))?;
        Ok(Self { file })
    }

    /// Returns when a command is reading it.
    pub fn reached(&self) -> Result<Waiting, String> {
        let started = Instant::now();
        // Without a reader it cannot be opened this way.
        let mut options = fs::OpenOptions::new();
        options.write(true).custom_flags(nonblocking());
        loop {
            match options.open(&self.file) {
                Ok(_writer) => return Ok(Waiting { _writer }),
                Err(error) if started.elapsed() > Duration::from_secs(30) => {
                    return Err(format!(
                        "no command came to {}: {error}",
                        self.file.display()
                    ));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

fn nonblocking() -> i32 {
    rustix::fs::OFlags::NONBLOCK.bits() as i32
}
