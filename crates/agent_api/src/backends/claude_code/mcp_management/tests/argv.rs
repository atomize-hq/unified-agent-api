use std::{collections::BTreeMap, ffi::OsString};

use crate::mcp::AgentWrapperMcpAddTransport;

use super::super::{
    claude_mcp_add_argv, claude_mcp_get_argv, claude_mcp_list_argv, claude_mcp_remove_argv,
};

fn words(argv: Vec<OsString>) -> Vec<String> {
    let word = |item: OsString| item.into_string().expect("UTF-8");
    argv.into_iter().map(word).collect()
}

#[test]
fn list_get_and_remove_are_pinned() {
    assert_eq!(words(claude_mcp_list_argv()), ["mcp", "list"]);
    assert_eq!(words(claude_mcp_get_argv("a b")), ["mcp", "get", "a b"]);
    let remove = ["mcp", "remove", "--scope", "user", "a b"];
    assert_eq!(words(claude_mcp_remove_argv("a b")), remove);
}

#[test]
fn a_program_is_added_after_a_separator_with_its_variables_in_order() {
    let transport = AgentWrapperMcpAddTransport::Stdio {
        command: vec!["node".to_string()],
        args: vec!["server.js".to_string(), "--env".to_string()],
        env: BTreeMap::from([
            ("BETA".to_string(), "two".to_string()),
            ("ALPHA".to_string(), "one".to_string()),
        ]),
    };
    let expected = "mcp add --scope user --transport stdio --env ALPHA=one --env BETA=two -- demo \
                    node server.js --env";
    let added = words(claude_mcp_add_argv("demo", &transport));
    assert_eq!(added.join(" "), expected);
}

#[test]
fn a_url_is_added_with_the_name_of_its_token_variable_and_never_the_value() {
    let add = |bearer_token_env_var| {
        let transport = AgentWrapperMcpAddTransport::Url {
            url: "https://example.test/mcp".to_string(),
            bearer_token_env_var,
        };
        words(claude_mcp_add_argv("demo", &transport))
    };
    let start = ["mcp", "add", "--scope", "user", "--transport", "http"];
    let end = ["--", "demo", "https://example.test/mcp"];
    assert_eq!(add(None), [&start[..], &end].concat());
    let header = ["--header", "Authorization: Bearer ${TOKEN_ENV}"];
    let expected = [&start[..], &header, &end].concat();
    assert_eq!(add(Some("TOKEN_ENV".to_string())), expected);
}
