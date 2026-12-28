//! Restricted runtime advertising: the capability data that `agent_api` compiles in, generated from
//! the registry. `runtime_advertising_bridge.rs` asks the real backends whether it is true.
use crate::agent_registry::AgentRegistry;
use clap::Parser;
use quote::ToTokens;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[allow(dead_code)]
#[path = "../../../agent_api/src/runtime_advertising/evaluator.rs"]
mod evaluator;
pub mod projection;

pub const DATA: &str = "crates/agent_api/src/runtime_advertising/data.rs";

#[derive(Debug, Parser)]
pub struct Args {
    /// Check the generated data without writing.
    #[arg(long)]
    pub check: bool,
}

pub fn workspace_root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    cwd.ancestors()
        .find(|p| fs::read_to_string(p.join("Cargo.toml")).is_ok_and(|s| s.contains("[workspace]")))
        .map(PathBuf::from)
        .ok_or_else(|| "not in a Cargo workspace".into())
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Operational(String),
}

impl Error {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Invalid(_) => 2,
            Self::Operational(_) => 1,
        }
    }
}

pub fn run(args: Args) -> Result<(), Error> {
    let root = workspace_root().map_err(Error::Operational)?;
    run_in_workspace(&root, args)
}

fn run_in_workspace(root: &Path, args: Args) -> Result<(), Error> {
    if args.check {
        return check_in_workspace(root).map_err(Error::Invalid);
    }
    let source = render(root).map_err(Error::Invalid)?;
    fs::write(root.join(DATA), source).map_err(|e| Error::Operational(e.to_string()))
}

fn render(root: &Path) -> Result<String, String> {
    let registry = AgentRegistry::load(root).map_err(|e| e.to_string())?;
    Ok(projection::render(&projection::project(&registry)?))
}

pub fn check_in_workspace(root: &Path) -> Result<(), String> {
    let path = root.join(DATA);
    let committed = fs::read_to_string(&path).map_err(|e| format!("read {DATA}: {e}"))?;
    if tokens(&committed)? != tokens(&render(root)?)? {
        return Err(format!(
            "{DATA} is stale; regenerate with `cargo run -p xtask -- runtime-advertising-model`"
        ));
    }
    Ok(())
}

/// The code without its layout, which `cargo fmt` decides.
fn tokens(source: &str) -> Result<String, String> {
    let file = syn::parse_file(source).map_err(|e| format!("parse {DATA}: {e}"))?;
    Ok(file.to_token_stream().to_string())
}
