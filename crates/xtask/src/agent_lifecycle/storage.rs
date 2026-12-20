use std::{fs, path::Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use super::{support_depth, validation, LifecycleError, LifecycleState, PublicationReadyPacket};

pub(super) fn now_rfc3339() -> Result<String, LifecycleError> {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(|err| LifecycleError::Internal(format!("format timestamp: {err}")))
}

pub(super) fn file_sha256(
    workspace_root: &Path,
    relative_path: &str,
) -> Result<String, LifecycleError> {
    let resolved = validation::resolve_repo_relative_path(workspace_root, relative_path)?;
    let bytes = fs::read(&resolved)
        .map_err(|err| LifecycleError::Internal(format!("read {}: {err}", resolved.display())))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

pub(super) fn load_json_file<T: for<'de> Deserialize<'de>>(
    workspace_root: &Path,
    relative_path: &str,
) -> Result<T, LifecycleError> {
    let resolved = validation::resolve_repo_relative_path(workspace_root, relative_path)?;
    let bytes = fs::read(&resolved)
        .map_err(|err| LifecycleError::Validation(format!("read {}: {err}", resolved.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|err| LifecycleError::Validation(format!("parse {}: {err}", resolved.display())))
}

pub(super) fn write_json_file<T: Serialize>(
    workspace_root: &Path,
    relative_path: &str,
    value: &T,
) -> Result<(), LifecycleError> {
    let resolved = validation::resolve_repo_relative_path_for_write(workspace_root, relative_path)?;
    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            LifecycleError::Internal(format!("create {}: {err}", parent.display()))
        })?;
    }
    let mut json = serde_json::to_vec_pretty(value)
        .map_err(|err| LifecycleError::Internal(format!("serialize {relative_path}: {err}")))?;
    json.push(b'\n');
    fs::write(&resolved, json)
        .map_err(|err| LifecycleError::Internal(format!("write {}: {err}", resolved.display())))
}

pub fn write_lifecycle_state(
    workspace_root: &Path,
    relative_path: &str,
    state: &LifecycleState,
) -> Result<(), LifecycleError> {
    check_lifecycle_state_write(workspace_root, relative_path, state)?;
    write_json_file(workspace_root, relative_path, state)
}

/// Every check `write_lifecycle_state` makes, without writing. A command that writes other files
/// first runs this before its first write, so a refusal leaves nothing half written.
pub fn check_lifecycle_state_write(
    workspace_root: &Path,
    relative_path: &str,
    state: &LifecycleState,
) -> Result<(), LifecycleError> {
    check_output(workspace_root, relative_path, "lifecycle writer", || {
        state.validate()?;
        serde_json::to_vec(state).map_err(|e| LifecycleError::Internal(e.to_string()))
    })?;
    check_depth_preserved(workspace_root, relative_path, state)
}

pub fn write_publication_ready_packet(
    workspace_root: &Path,
    relative_path: &str,
    packet: &PublicationReadyPacket,
) -> Result<(), LifecycleError> {
    check_publication_ready_packet_write(workspace_root, relative_path, packet)?;
    write_json_file(workspace_root, relative_path, packet)
}

/// Every check `write_publication_ready_packet` makes, without writing.
pub fn check_publication_ready_packet_write(
    workspace_root: &Path,
    relative_path: &str,
    packet: &PublicationReadyPacket,
) -> Result<(), LifecycleError> {
    check_output(
        workspace_root,
        relative_path,
        "publication packet writer",
        || {
            packet.validate()?;
            serde_json::to_vec(packet).map_err(|e| LifecycleError::Internal(e.to_string()))
        },
    )
}

/// The depth checks both writers share. `value` is validated only once the workspace is admitted.
fn check_output(
    workspace_root: &Path,
    relative_path: &str,
    route: &str,
    value: impl FnOnce() -> Result<Vec<u8>, LifecycleError>,
) -> Result<(), LifecycleError> {
    let beside =
        xtask::depth_routes::beside(workspace_root, route).map_err(LifecycleError::Validation)?;
    let bytes = value()?;
    match beside {
        Some(beside) => beside.check(route, &[(relative_path.into(), &bytes)], &[]),
        None => xtask::depth_routes::refuse_output(
            workspace_root,
            Path::new(relative_path),
            &bytes,
            route,
        ),
    }
    .map_err(LifecycleError::Validation)
}

/// Whether writing `state` at `relative_path` would keep the depth fields of the state already
/// there byte for byte, without writing anything. A writer that makes other changes first calls
/// this before its first change, so a refusal leaves nothing half written.
pub fn check_depth_preserved(
    workspace_root: &Path,
    relative_path: &str,
    state: &LifecycleState,
) -> Result<(), LifecycleError> {
    let destination =
        validation::resolve_repo_relative_path_for_write(workspace_root, relative_path)?;
    let previous = match fs::read(&destination) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(LifecycleError::Internal(format!(
                "read {}: {err}",
                destination.display()
            )))
        }
    };
    support_depth::require_preserved(previous.as_deref(), state)
}
