//! Restricted runtime advertising: generated registry projection and fail-closed source views.
use clap::Parser;
use std::{fs, path::PathBuf};

mod conformance;
#[allow(dead_code)]
#[path = "../../../agent_api/src/runtime_advertising/evaluator.rs"]
mod evaluator;
pub(crate) mod features;
mod graph;
pub mod projection;
pub mod revision;
pub mod source;

pub const DATA: &str = "crates/agent_api/src/runtime_advertising/data.rs";

#[derive(Debug, Parser)]
pub struct Args {
    /// Check generated data and runtime conformance without writing.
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

fn prepare(root: &std::path::Path, check: bool) -> Result<String, String> {
    let source = source::Source::workspace(root)?;
    conformance::check(&source, &projection::AGENTS)?;
    features::Features::load(&source, &projection::AGENTS)?;
    source.optional(DATA)?;
    let registry = if check {
        check_registry(root, &source)?
    } else {
        crate::agent_registry::AgentRegistry::parse(
            &source.read(crate::agent_registry::REGISTRY_RELATIVE_PATH)?,
        )
        .map_err(|e| e.to_string())?
    };
    Ok(projection::render(&projection::project(&registry)?))
}

fn check_registry(
    root: &std::path::Path,
    source: &source::Source,
) -> Result<crate::agent_registry::AgentRegistry, String> {
    // Preserve Source's regular-file checks and bind this loader's bytes to the authenticated
    // registry. The routed load retains the production parser when no profile is installed.
    let raw = source.read(crate::agent_registry::REGISTRY_RELATIVE_PATH)?;
    let registry = crate::isolated_maintenance::registry(root).map_err(|e| e.to_string())?;
    if crate::agent_registry::AgentRegistry::parse_unenforced(&raw).map_err(|e| e.to_string())?
        != registry
    {
        return Err("runtime advertising registry differs from authenticated reading".into());
    }
    Ok(registry)
}

pub fn run(args: Args) -> Result<(), Error> {
    let root = workspace_root().map_err(Error::Operational)?;
    run_in_workspace(&root, args)
}

pub fn run_in_workspace(root: &std::path::Path, args: Args) -> Result<(), Error> {
    if args.check {
        return check_in_workspace(root).map_err(Error::Invalid);
    }
    let reporting =
        xtask::depth_routes::reporting(root, xtask::depth_routes::Route::RuntimeAdvertising)
            .map_err(Error::Invalid)?;
    let source = prepare(root, false).map_err(Error::Invalid)?;
    if let Some(reporting) = reporting {
        return reporting
            .deliver(vec![(DATA.into(), source.into_bytes())])
            .map(drop)
            .map_err(Error::Invalid);
    }
    fs::create_dir_all(root.join(DATA).parent().unwrap())
        .map_err(|e| Error::Operational(e.to_string()))?;
    fs::write(root.join(DATA), source).map_err(|e| Error::Operational(e.to_string()))?;
    Ok(())
}

/// Both preparation and revision loading authenticate the routed registry read-only.
pub fn check_in_workspace(root: &std::path::Path) -> Result<(), String> {
    crate::readonly_gates::with_readonly_route(root, || check_current(root))
}

pub(crate) fn check_current(root: &std::path::Path) -> Result<(), String> {
    prepare(root, true)?;
    revision::Revision::workspace(root).map(drop)
}
