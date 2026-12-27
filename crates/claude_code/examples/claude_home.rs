//! Keeps Claude Code's settings, sign-in and sessions in a folder of the app's own.
//!
//! - A fresh temporary folder: `cargo run -p unified-agent-api-claude-code --example claude_home`
//! - A folder of your choice: add `-- --home /path/to/folder`
//! - Start with your own settings and plugins: add `-- --seed`

use std::{env, error::Error, path::PathBuf};

use claude_code::ClaudeClient;
use tempfile::TempDir;

#[path = "support/real_cli.rs"]
mod real_cli;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let mut home: Option<PathBuf> = None;
    let mut seed = false;

    while let Some(a) = args.next() {
        match a.as_str() {
            "--home" => {
                let v = args.next().ok_or("missing value for --home")?;
                home = Some(PathBuf::from(v));
            }
            "--seed" => seed = true,
            other => {
                return Err(format!("unknown arg: {other}").into());
            }
        }
    }

    let temp;
    let home = match home {
        Some(p) => p,
        None => {
            temp = TempDir::new()?;
            temp.path().join("claude-home")
        }
    };

    let mut builder = ClaudeClient::builder()
        .binary(real_cli::resolve_binary())
        .claude_home(&home);

    if seed {
        builder = builder.seed_profile_from_current_user_home();
    }

    let client = builder.build();
    println!("settings folder: {}", home.display());

    let out = client.version().await?;
    print!("{}", String::from_utf8_lossy(&out.stdout));
    Ok(())
}
