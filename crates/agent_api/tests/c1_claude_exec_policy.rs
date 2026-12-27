#![cfg(feature = "claude_code")]

#[path = "c1_claude_exec_policy/claude_home.rs"]
mod claude_home;
#[path = "c1_claude_exec_policy/external_sandbox.rs"]
mod external_sandbox;
#[path = "support/fake_sandbox_claude.rs"]
mod fake_sandbox;
#[path = "c1_claude_exec_policy/launch_settings.rs"]
mod launch_settings;
#[cfg(unix)]
#[path = "c1_claude_exec_policy/protection.rs"]
mod protection;
#[path = "c1_claude_exec_policy/sessions.rs"]
mod sessions;
#[path = "c1_claude_exec_policy/support.rs"]
mod support;
