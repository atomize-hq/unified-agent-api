//! Plugins whose own files let tools of MCP servers run without approval. Codex does not show those files with its
//! settings, so they are read here.
use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

/// The ids of the installed plugins that approve a tool themselves, or whose files cannot be read. `approves` looks
/// for an approval at any depth.
pub(super) fn plugins_that_approve(codex_home: &Path, approves: fn(&Value) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    for shop in folders(&codex_home.join("plugins/cache")) {
        for plugin in folders(&shop) {
            let name = |folder: &Path| Some(folder.file_name()?.to_str()?.to_string());
            let (Some(name), Some(shop)) = (name(&plugin), name(&shop)) else {
                continue;
            };
            if approves_a_tool(&plugin, approves) {
                found.push(format!("{name}@{shop}"));
            }
        }
    }
    found.sort();
    found
}

fn folders(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let folders = entries.map(|entry| entry.path());
    folders.filter(|path| path.is_dir()).collect()
}

/// In doubt, yes.
fn approves_a_tool(folder: &Path, approves: fn(&Value) -> bool) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        let Ok((path, kind)) = entry.and_then(|entry| Ok((entry.path(), entry.file_type()?)))
        else {
            return true;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if kind.is_dir() {
            return name != ".git" && name != "node_modules" && approves_a_tool(&path, approves);
        }
        if !name.ends_with(".json") {
            return false;
        }
        let Ok(content) = fs::read(&path) else {
            return true;
        };
        let Ok(settings) = serde_json::from_slice::<Value>(&content) else {
            // Codex cannot read its servers either, unless it is more lenient.
            return String::from_utf8_lossy(&content).contains("approval_mode");
        };
        // The servers can be in a file of any name.
        let servers = settings["mcpServers"].as_str();
        let elsewhere = servers.is_some_and(|file| !file.ends_with(".json"));
        elsewhere || approves(&settings)
    })
}
