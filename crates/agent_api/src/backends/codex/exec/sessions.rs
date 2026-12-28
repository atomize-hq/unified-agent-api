//! Which recorded session was used last in a folder.
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use codex::mcp::{CodexAppServer, McpError, ThreadListParams, ThreadListSortKey};

/// Every kind of session a caller may resume or fork.
const SOURCES: [&str; 10] = [
    "cli",
    "vscode",
    "exec",
    "appServer",
    "subAgent",
    "subAgentReview",
    "subAgentCompact",
    "subAgentThreadSpawn",
    "subAgentOther",
    "unknown",
];

/// The 32 digits of a session id. Codex names every session by a UUID and reports it one way, but takes
/// it in either case, without hyphens, in braces or as a URN. It takes anything else for a name a user
/// gave, and `codex exec resume` opens a new session when there is none of that name.
pub(super) fn thread_digits(id: &str) -> Option<String> {
    let braced = || id.strip_prefix('{')?.strip_suffix('}');
    let wrapped = id.strip_prefix("urn:uuid:").or_else(braced);
    let bare = wrapped.unwrap_or(id);
    let hyphens = [8, 13, 18, 23]
        .iter()
        .all(|at| bare.as_bytes().get(*at) == Some(&b'-'));
    if !hyphens && (wrapped.is_some() || bare.contains('-')) {
        return None;
    }
    let mut digits = bare.replace('-', "");
    digits.make_ascii_lowercase();
    let whole = digits.len() == 32 && digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    whole.then_some(digits)
}

/// Whether Codex answered for the session it was asked for, in whichever spelling.
pub(super) fn same_thread(asked: &str, answered: &str) -> bool {
    let digits = thread_digits(asked);
    asked == answered || (digits.is_some() && digits == thread_digits(answered))
}

/// Reads every page of `thread/list` for `cwd`. Codex filters by folder itself; a session it
/// reports for another folder, or for none, is never selected.
pub(super) async fn select_last(
    server: &CodexAppServer,
    cwd: &Path,
) -> Result<Option<String>, McpError> {
    let folder = Folder::new(cwd);
    let mut seen = HashSet::new();
    let mut cursor = None;
    let mut last = None;
    loop {
        let page = server
            .thread_list(ThreadListParams {
                cwd: Some(cwd.to_path_buf()),
                cursor,
                limit: Some(100),
                sort_key: Some(ThreadListSortKey::UpdatedAt),
                archived: Some(false),
                model_providers: Some(Vec::new()),
                source_kinds: Some(SOURCES.map(str::to_string).to_vec()),
            })
            .await?;
        let here = page
            .data
            .into_iter()
            .filter(|thread| thread.cwd.as_deref().is_some_and(|cwd| folder.is(cwd)))
            .map(|thread| (thread.updated_at, thread.created_at, thread.id));
        last = last.into_iter().chain(here).max();
        match page.next_cursor {
            None => return Ok(last.map(|(_, _, id)| id)),
            Some(next) if seen.insert(next.clone()) => cursor = Some(next),
            Some(_) => {
                return Err(McpError::Transport(
                    "thread/list pagination cursor repeated".into(),
                ))
            }
        }
    }
}

/// A folder under the name the run uses and the one it resolves to.
struct Folder {
    named: PathBuf,
    resolved: Option<PathBuf>,
}

impl Folder {
    fn new(path: &Path) -> Self {
        Self {
            named: path.to_path_buf(),
            resolved: std::fs::canonicalize(path).ok(),
        }
    }
    /// Codex reports absolute paths. Any other would be read from wherever this process runs.
    fn is(&self, other: &Path) -> bool {
        other.is_absolute()
            && (self.named == other
                || self.resolved.is_some() && self.resolved == std::fs::canonicalize(other).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `codex exec resume` 0.156.1 took for the session, and what it took for a name.
    #[test]
    fn only_what_codex_takes_for_an_id_is_one() {
        let id = "0199aaaa-1111-7111-8111-11111111111f";
        let bare = id.replace('-', "");
        let spellings = [id.to_string(), id.to_uppercase(), bare.clone()];
        let wrapped = [format!("{{{id}}}"), format!("urn:uuid:{id}")];
        for id in spellings.iter().chain(&wrapped) {
            assert_eq!(thread_digits(id), Some(bare.clone()), "{id}");
        }
        for name in [
            "",
            "my session",
            "--last",
            &format!("{{{bare}}}"),
            &format!("urn:uuid:{bare}"),
            &format!("URN:UUID:{id}"),
            &format!("urn:uuid:{{{id}}}"),
            &format!("{{{id}"),
            &format!(" {id}"),
            &format!("{id}\n"),
            &format!("{bare}-"),
            &format!("{}-{}", &bare[..4], &bare[4..]),
            "0199aaa-a1111-7111-8111-11111111111f",
            "0199aaaa-1111-7111-8111-1111111111-f",
            "0199aaaa-1111-7111-8111-11111111111g",
            "0199aaaa-1111-7111-8111-11111111111\u{e9}",
        ] {
            assert_eq!(thread_digits(name), None, "{name}");
        }
    }
}
