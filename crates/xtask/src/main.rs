#![forbid(unsafe_code)]

mod agent_api_backend_type_leak_guard;
mod capability_matrix_audit;
mod claude_snapshot;
mod claude_wrapper_coverage;
mod codex_snapshot;
mod codex_wrapper_coverage;
mod release_constraint;
mod version_bump;
mod wrapper_coverage_shared;

pub use xtask::{
    capability_matrix, manifest_acquisition, manifest_report, manifest_snapshot_schema,
    manifest_union, manifest_validate, manifest_version_metadata, runtime_advertising,
    support_matrix,
};

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "xtask")]
#[command(about = "Project automation tasks")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Work with one agent.
    #[command(subcommand)]
    Agent(xtask::agent_check::AgentCommand),
    /// Guard against backend crate types leaking into the public agent_api surface.
    AgentApiBackendTypeLeakGuard(agent_api_backend_type_leak_guard::Args),
    /// Generate a Codex CLI snapshot manifest under `cli_manifests/codex/`.
    CodexSnapshot(codex_snapshot::Args),
    /// Generate a Claude Code CLI snapshot manifest under `cli_manifests/claude_code/`.
    ClaudeSnapshot(claude_snapshot::Args),
    /// Generate `cli_manifests/codex/wrapper_coverage.json` from wrapper source of truth.
    CodexWrapperCoverage(codex_wrapper_coverage::CliArgs),
    /// Generate `cli_manifests/claude_code/wrapper_coverage.json` from wrapper source of truth.
    ClaudeWrapperCoverage(claude_wrapper_coverage::CliArgs),
    /// Resolve the multi-target acquisition plan for one agent at one upstream version.
    ManifestAcquisitionPlan(manifest_acquisition::Args),
    /// Merge per-target snapshots into a union snapshot under any `--root` manifest directory.
    ManifestUnion(manifest_union::Args),
    /// Generate deterministic coverage reports under `<root>/reports/<version>/`.
    ManifestReport(manifest_report::Args),
    /// Materialize `<root>/versions/<version>.json` deterministically.
    ManifestVersionMetadata(manifest_version_metadata::Args),
    /// Validate committed parity artifacts under any `--root` manifest directory.
    ManifestValidate(manifest_validate::Args),
    /// Generate or check the restricted runtime capability model.
    RuntimeAdvertisingModel(runtime_advertising::Args),
    /// Generate or verify the universal agent capability matrix markdown.
    CapabilityMatrix(capability_matrix::Args),
    /// Audit the capability matrix for orthogonality invariants.
    CapabilityMatrixAudit(capability_matrix_audit::Args),
    /// Generate support publication JSON and Markdown outputs from committed manifest evidence.
    SupportMatrix(support_matrix::Args),
    /// Bump the workspace release version and exact inter-crate publish pins.
    VersionBump(version_bump::Args),
}

fn main() {
    let exit_code = match Cli::parse().command {
        Command::Agent(command) => xtask::agent_check::run(command),
        Command::AgentApiBackendTypeLeakGuard(args) => {
            exit_code(agent_api_backend_type_leak_guard::run(args))
        }
        Command::CodexSnapshot(args) => exit_code(codex_snapshot::run(args)),
        Command::ClaudeSnapshot(args) => exit_code(claude_snapshot::run(args)),
        Command::CodexWrapperCoverage(args) => exit_code(codex_wrapper_coverage::run(args)),
        Command::ClaudeWrapperCoverage(args) => exit_code(claude_wrapper_coverage::run(args)),
        Command::ManifestAcquisitionPlan(args) => {
            exit_code_by(manifest_acquisition::run(args), |err| err.exit_code())
        }
        Command::ManifestUnion(args) => exit_code(manifest_union::run(args)),
        Command::ManifestReport(args) => exit_code(manifest_report::run(args)),
        Command::ManifestVersionMetadata(args) => exit_code(manifest_version_metadata::run(args)),
        Command::ManifestValidate(args) => manifest_validate::run(args),
        Command::RuntimeAdvertisingModel(args) => {
            exit_code_by(runtime_advertising::run(args), |err| err.exit_code())
        }
        Command::CapabilityMatrix(args) => exit_code(capability_matrix::run(args)),
        Command::CapabilityMatrixAudit(args) => exit_code(capability_matrix_audit::run(args)),
        Command::SupportMatrix(args) => exit_code(support_matrix::run(args)),
        Command::VersionBump(args) => exit_code(version_bump::run(args)),
    };
    std::process::exit(exit_code);
}

fn exit_code<E: std::fmt::Display>(result: Result<(), E>) -> i32 {
    exit_code_by(result, |_| 1)
}

fn exit_code_by<E: std::fmt::Display>(result: Result<(), E>, code: impl FnOnce(&E) -> i32) -> i32 {
    match result {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            code(&err)
        }
    }
}
