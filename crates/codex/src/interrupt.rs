//! Asking a child to end before it is killed.
//!
//! An agent runs commands of its own. When it is killed they can go on without it; when it is interrupted it
//! ends them itself.
use std::time::Duration;
use tokio::process::Child;

/// How long an interrupted agent may take to end the commands it runs before it is killed.
pub(crate) const INTERRUPT_LIMIT: Duration = Duration::from_secs(5);

/// Asks the child to end, and says whether it was asked.
#[cfg(unix)]
pub(crate) fn interrupt(child: &Child) -> bool {
    use rustix::process::{kill_process, Pid, Signal};
    // There is an id only until the child was waited for, so it cannot name another process.
    let id = child.id().and_then(|id| i32::try_from(id).ok());
    let pid = id.and_then(Pid::from_raw);
    pid.is_some_and(|pid| kill_process(pid, Signal::INT).is_ok())
}

#[cfg(not(unix))]
pub(crate) fn interrupt(_: &Child) -> bool {
    false
}
