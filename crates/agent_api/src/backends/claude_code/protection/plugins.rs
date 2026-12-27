//! The user's plugins that have to be turned off, because the hooks of a plugin run at every level.
use std::{fs, path::Path};

use claude_code::{ClaudeClient, ClaudeCodeError, ClaudeProcessCustody};
use serde_json::Value;

use crate::backends::claude_code::custom_settings::REFUSED_HOOKS;

pub(super) async fn plugins_with_approval_hooks(
    client: &ClaudeClient,
    custody: &ClaudeProcessCustody,
    answer: &Value,
) -> Result<Vec<String>, ClaudeCodeError> {
    let plugins = answer["effective"]["enabledPlugins"].as_object();
    let plugins = plugins.into_iter().flatten();
    let on: Vec<_> = plugins
        .filter(|(_, on)| !matches!(on, Value::Null | Value::Bool(false)))
        .map(|(id, _)| id.clone())
        .collect();
    if on.is_empty() {
        return Ok(on);
    }
    let installed = client.installed_plugins_with_custody(custody).await?;
    let config_dir = client.config_dir().unwrap_or_default();
    let harmless = |id: &String| {
        let mut copies = installed
            .iter()
            .filter(|plugin| plugin.id == *id)
            .peekable();
        copies.peek().is_some()
            && copies.all(|plugin| !names_approval_hook(&plugin.folder))
            && !shop_names_approval_hook(id, &config_dir).unwrap_or(true)
    };
    Ok(on.into_iter().filter(|id| !harmless(id)).collect())
}

/// Whether the entry of a plugin in its marketplace brings such a hook. Nothing when the entry is not found.
fn shop_names_approval_hook(id: &str, config_dir: &Path) -> Option<bool> {
    let read = |file: &Path| serde_json::from_slice::<Value>(&fs::read(file).ok()?).ok();
    let (name, shop) = id.rsplit_once('@')?;
    let shops = read(&config_dir.join("plugins/known_marketplaces.json"))?;
    let place = Path::new(shops[shop]["installLocation"].as_str()?);
    let shop = match place.is_file() {
        true => read(place),
        false => read(&place.join(".claude-plugin/marketplace.json")),
    }?;
    let entries = shop["plugins"].as_array()?.iter();
    let mut entries = entries.filter(|entry| entry["name"] == name).peekable();
    entries.peek()?;
    Some(entries.any(brings_approval_hook))
}

fn is_approval_hook(text: &str) -> bool {
    REFUSED_HOOKS.iter().any(|hook| text.contains(hook))
}

/// In any place, and in doubt yes: hooks can also be in a file of any name.
fn brings_approval_hook(value: &Value) -> bool {
    let elsewhere = |hooks: &Value| match hooks {
        Value::String(file) => !file.ends_with(".json"),
        _ => false,
    };
    match value {
        Value::String(text) => is_approval_hook(text),
        Value::Array(items) => items.iter().any(brings_approval_hook),
        Value::Object(entries) => entries.iter().any(|(name, value)| {
            let files = value
                .as_array()
                .is_some_and(|all| all.iter().any(elsewhere));
            is_approval_hook(name)
                || name == "hooks" && (files || elsewhere(value))
                || brings_approval_hook(value)
        }),
        _ => false,
    }
}

/// Whether a plugin's settings, skills or agents bring such a hook. In doubt, yes.
fn names_approval_hook(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return true;
    };
    for entry in entries {
        let Ok((path, kind)) = entry.and_then(|entry| Ok((entry.path(), entry.file_type()?)))
        else {
            return true;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if kind.is_dir() {
            if name != ".git" && name != "node_modules" && names_approval_hook(&path) {
                return true;
            }
            continue;
        }
        let ending = path.extension().unwrap_or_default().to_string_lossy();
        let (json, page) = (ending == "json", ending == "md");
        if !json && !page {
            continue;
        }
        let Ok(content) = fs::read(&path) else {
            return true;
        };
        let content = String::from_utf8_lossy(&content);
        let found = match page {
            // Of a page only the part between the first two lines of dashes counts.
            true => {
                let settings = content.split("---").nth(1).unwrap_or_default();
                // YAML can write a letter as its number.
                let hidden = [r"\u", r"\U", r"\x"]
                    .iter()
                    .any(|start| settings.contains(start));
                hidden || is_approval_hook(settings)
            }
            // Other JSON files of a plugin need not be valid. Such a one cannot bring hooks.
            false => match serde_json::from_str(&content) {
                Ok(value) => brings_approval_hook(&value),
                Err(_) => is_approval_hook(&content) || content.contains(r"\u"),
            },
        };
        if found {
            return true;
        }
    }
    false
}
