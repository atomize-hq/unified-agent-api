use std::ffi::OsString;

use crate::mcp::AgentWrapperMcpAddTransport;

fn argv<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<OsString> {
    items.into_iter().map(OsString::from).collect()
}

pub(super) fn claude_mcp_list_argv() -> Vec<OsString> {
    argv(["mcp", "list"])
}

pub(super) fn claude_mcp_get_argv(name: &str) -> Vec<OsString> {
    argv(["mcp", "get", name])
}

/// Of the user's servers, as `add` puts them there. Without a scope Claude Code refuses a name that a
/// project has too.
pub(super) fn claude_mcp_remove_argv(name: &str) -> Vec<OsString> {
    argv(["mcp", "remove", "--scope", "user", name])
}

/// Claude Code's own default scope is the folder it runs in, so a run anywhere else would not have the
/// server.
///
/// `--env` and `--header` take every word that follows, up to the next option or `--`.
pub(super) fn claude_mcp_add_argv(
    name: &str,
    transport: &AgentWrapperMcpAddTransport,
) -> Vec<OsString> {
    let mut add = argv(["mcp", "add", "--scope", "user", "--transport"]);
    match transport {
        AgentWrapperMcpAddTransport::Stdio { command, args, env } => {
            add.push("stdio".into());
            for (key, value) in env {
                add.extend(["--env".into(), format!("{key}={value}").into()]);
            }
            add.extend(argv(["--", name]));
            add.extend(command.iter().chain(args).map(OsString::from));
        }
        AgentWrapperMcpAddTransport::Url {
            url,
            bearer_token_env_var,
        } => {
            add.push("http".into());
            if let Some(variable) = bearer_token_env_var {
                // Saved as it stands here. Claude Code puts the value in when it connects.
                let header = format!("Authorization: Bearer ${{{variable}}}");
                add.extend(["--header".into(), header.into()]);
            }
            add.extend(argv(["--", name, url]));
        }
    }
    add
}
