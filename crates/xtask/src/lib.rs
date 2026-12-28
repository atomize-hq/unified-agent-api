#![forbid(unsafe_code)]

extern crate self as xtask;

pub mod agent_check;
pub mod agent_registry;
mod agent_update;
pub mod capability_matrix;
pub mod capability_projection;
pub mod capability_publication;
pub mod manifest_acquisition;
pub mod manifest_report;
pub mod manifest_snapshot_schema;
pub mod manifest_union;
pub mod manifest_validate;
pub mod manifest_version_metadata;
mod root_intake_layout;
pub mod runtime_advertising;
pub mod support_matrix;
