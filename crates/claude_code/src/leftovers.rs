//! Ending what a crashed agent leaves behind.
//!
//! An agent that is killed or crashes cannot end the commands and helpers it started. They all inherit its
//! environment, so a mark in there finds them, also when they moved to a session of their own. Only Linux shows
//! the environment of another process reliably; elsewhere they stay.
use std::{
    process::ExitStatus,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::process::Command;

const NAME: &str = "UNIFIED_AGENT_API_PROCESS";

/// What only the processes of one child have in their environment.
#[derive(Debug)]
pub(crate) struct Mark {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    value: String,
    /// Only of a child that may leave nothing at all.
    group: Option<u32>,
}

impl Mark {
    pub(crate) fn put_on(command: &mut Command) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let value = format!(
            "{}-{}-{}",
            std::process::id(),
            time.unwrap_or_default().as_nanos(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        );
        command.env(NAME, &value);
        Self { value, group: None }
    }

    /// Nothing of this child may stay, also when it ended by itself. It has to be the first of a process group.
    pub(crate) fn nothing_stays(&mut self, group: Option<u32>) {
        self.group = group;
    }

    /// Ends what is left when the child did not end by itself, or only because it was `stopped`. A child that
    /// did has cleaned up, and what it left running was meant to stay.
    pub(crate) fn end_leftovers(&self, status: Option<&ExitStatus>, stopped: bool) {
        let by_itself = !stopped && status.is_some_and(|status| status.code().is_some());
        match self.group {
            Some(group) => end_group(group),
            None if by_itself => return,
            None => {}
        }
        // What is found could start something else before it ends.
        for _ in 0..10 {
            if self.end_found() == 0 {
                return;
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn end_found(&self) -> usize {
        use rustix::process::{pidfd_open, pidfd_send_signal, Pid, PidfdFlags, Signal};
        let entry = format!("{NAME}={}", self.value).into_bytes();
        let Ok(processes) = std::fs::read_dir("/proc") else {
            return 0;
        };
        let ended = processes.filter_map(|process| {
            let id = process.ok()?.file_name().to_str()?.parse().ok()?;
            // Opened before its environment is read, so the signal cannot reach a later process with this id.
            let handle = pidfd_open(Pid::from_raw(id)?, PidfdFlags::empty()).ok()?;
            let environment = std::fs::read(format!("/proc/{id}/environ")).ok()?;
            let marked = environment.split(|byte| *byte == 0).any(|e| e == entry);
            marked.then(|| pidfd_send_signal(handle, Signal::KILL).ok())?
        });
        ended.count()
    }

    #[cfg(not(target_os = "linux"))]
    fn end_found(&self) -> usize {
        0
    }
}

/// This works on every Unix, for all that stayed in the group.
#[cfg(unix)]
fn end_group(group: u32) {
    use rustix::process::{kill_process_group, Pid, Signal};
    let group = i32::try_from(group).ok().and_then(Pid::from_raw);
    if let Some(group) = group {
        let _ = kill_process_group(group, Signal::KILL);
    }
}

#[cfg(not(unix))]
fn end_group(_: u32) {}
