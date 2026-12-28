//! What a file edit wrote. `codex exec` prints only the names of the files, but the log that Codex keeps of
//! each session has their text. Codex does not promise the shape of that log, so whatever cannot be found
//! or does not fit is left out, and `agent check codex` says when that happens to a new version.
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, File},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use codex::FileUpdate;
use serde_json::{Map, Value};

/// Codex may print an edit a moment before its log has it.
const PATIENCE: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(20);

/// The files of one edit, by path.
type Files = Map<String, Value>;

#[derive(Debug)]
pub(super) struct EditLog {
    sessions: PathBuf,
    /// Edits before this are of an earlier run of the same session.
    since_ms: u128,
    file: Option<PathBuf>,
    read_to: u64,
    /// The edits of this run, in the order Codex made them. One that was given to an event is taken out.
    edits: Vec<Option<Files>>,
    /// How many finished edits Codex has told of so far.
    told: usize,
    /// A log that let one edit wait in vain is not waited for again.
    patience: Duration,
}

/// Where Codex keeps its own files, for a run with this home and environment.
fn codex_home(home: Option<&Path>, env: &BTreeMap<String, String>, cwd: &Path) -> Option<PathBuf> {
    let filled = |path: &PathBuf| !path.as_os_str().is_empty();
    let of_run = |name: &str| env.get(name).map(PathBuf::from).filter(filled);
    let of_process = || std::env::var_os("CODEX_HOME").map(PathBuf::from);
    // The run's environment is set last, so it also wins over the home of the backend.
    let found = of_run("CODEX_HOME")
        .or_else(|| home.map(Path::to_path_buf))
        .or_else(|| of_process().filter(filled))
        .or_else(|| Some(of_run("HOME").or_else(std::env::home_dir)?.join(".codex")))?;
    Some(cwd.join(found))
}

/// The log of a session, looked for in the newest folders first: `<year>/<month>/<day>/rollout-<time>-<id>.jsonl`.
fn find(folder: &Path, ending: &str) -> Option<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    let name = |path: &PathBuf| path.file_name().and_then(OsStr::to_str).map(str::to_string);
    let is_log = |name: String| name.starts_with("rollout-") && name.ends_with(ending);
    let is_date = |name: String| name.bytes().all(|letter| letter.is_ascii_digit());
    let mut dates = paths.iter().filter(|path| name(path).is_some_and(is_date));
    let here = paths.iter().find(|path| name(path).is_some_and(is_log));
    here.cloned()
        .or_else(|| dates.find_map(|path| find(path, ending)))
}

impl EditLog {
    /// Made before Codex starts.
    pub(super) fn new(
        home: Option<&Path>,
        env: &BTreeMap<String, String>,
        cwd: &Path,
    ) -> Option<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            sessions: codex_home(home, env, cwd)?.join("sessions"),
            since_ms: now.as_millis(),
            file: None,
            read_to: 0,
            edits: Vec::new(),
            told: 0,
            patience: PATIENCE,
        })
    }

    /// Adds to the files of the next finished edit what the log has of them.
    pub(super) async fn complete(
        mut self,
        session: &str,
        changes: &mut [FileUpdate],
    ) -> Option<Self> {
        let at = self.told;
        self.told += 1;
        let ending = format!("-{session}.jsonl");
        let ends = tokio::time::Instant::now() + self.patience;
        while self.edits.len() <= at {
            let ending = ending.clone();
            let read = move || {
                self.read(&ending);
                self
            };
            self = tokio::task::spawn_blocking(read).await.ok()?;
            if self.edits.len() > at {
                break;
            }
            if tokio::time::Instant::now() >= ends {
                self.patience = Duration::ZERO;
                return Some(self);
            }
            tokio::time::sleep(STEP).await;
        }
        if let Some(files) = self.edits[at].take() {
            fill(changes, files);
        }
        Some(self)
    }

    /// Reads what was added to the log since the last time. A line that is still being written waits.
    fn read(&mut self, ending: &str) {
        if self.file.is_none() {
            self.file = find(&self.sessions, ending);
        }
        let Some(mut log) = self.file.as_ref().and_then(|path| File::open(path).ok()) else {
            return;
        };
        if log.seek(SeekFrom::Start(self.read_to)).is_err() {
            return;
        }
        let mut log = BufReader::new(log);
        let mut line = Vec::new();
        while let Ok(length) = log.read_until(b'\n', &mut line) {
            if !line.ends_with(b"\n") {
                return;
            }
            self.read_to += length as u64;
            self.edits.extend(edit(&line, self.since_ms).map(Some));
            line.clear();
        }
    }
}

/// The files of the edit that this line of the log tells of, if it does and the edit is not older.
fn edit(line: &[u8], since_ms: u128) -> Option<Files> {
    const MARK: &[u8] = b"\"FileChange\"";
    // Other lines can be large, and most are something else.
    line.windows(MARK.len()).find(|part| *part == MARK)?;
    let mut line: Value = serde_json::from_slice(line).ok()?;
    let event = &mut line["payload"];
    let is_edit = event["type"] == "item_completed" && event["item"]["type"] == "FileChange";
    let started = event["started_at_ms"].as_u64()?;
    if !is_edit || u128::from(started) < since_ms {
        return None;
    }
    match event["item"]["changes"].take() {
        Value::Object(files) => Some(files),
        _ => None,
    }
}

/// Only an edit of the very same files is the same edit.
fn fill(changes: &mut [FileUpdate], mut files: Files) {
    let known = |change: &FileUpdate| {
        change
            .path
            .to_str()
            .is_some_and(|path| files.contains_key(path))
    };
    if changes.len() != files.len() || !changes.iter().all(known) {
        return;
    }
    for change in changes {
        let found = change.path.to_str().and_then(|path| files.get_mut(path));
        for name in ["content", "unified_diff", "move_path"] {
            let value = found.as_ref().map(|found| &found[name]);
            if let Some(Value::String(text)) = value {
                change.extra.insert(name.into(), text.clone().into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "0199aaaa";
    /// Later than any run of these tests.
    const LATER: u64 = 9_000_000_000_000;

    fn logged(started: u64, files: Value) -> String {
        let item =
            json!({"type": "FileChange", "id": "x", "changes": files, "status": "completed"});
        let event = json!({"type": "item_completed", "item": item, "started_at_ms": started});
        format!("{}\n", json!({"type": "event_msg", "payload": event}))
    }

    fn added(path: &str, text: &str) -> Value {
        json!({path: {"type": "add", "content": text}})
    }

    fn told(path: &str) -> [FileUpdate; 1] {
        [serde_json::from_value(json!({"path": path, "kind": "add"})).unwrap()]
    }

    fn write(home: &Path, day: &str, session: &str, lines: &str) -> PathBuf {
        let folder = home.join("sessions/2026/01").join(day);
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("rollout-2026-01-{day}T00-00-00-{session}.jsonl"));
        fs::write(&file, lines).unwrap();
        file
    }

    fn open(home: &Path) -> EditLog {
        EditLog::new(Some(home), &BTreeMap::new(), Path::new("/")).unwrap()
    }

    /// What the next finished edit of `path` is given.
    async fn next(log: EditLog, path: &str) -> (EditLog, Value) {
        let mut changes = told(path);
        let log = log.complete(SESSION, &mut changes).await.unwrap();
        (log, json!(changes[0].extra))
    }

    #[tokio::test]
    async fn each_edit_gets_its_own_text_and_an_earlier_run_gives_none() {
        let home = tempfile::tempdir().unwrap();
        let lines = [
            logged(1, added("/a", "of an earlier run")),
            "no JSON, but \"FileChange\"\n".into(),
            format!(
                "{}\n",
                json!({"type": "event_msg", "payload": {"text": "\"FileChange\""}})
            ),
            logged(LATER, added("/a", "first")),
            logged(LATER, added("/a", "second")),
        ];
        write(home.path(), "01", SESSION, &lines.concat());
        write(
            home.path(),
            "02",
            "another",
            &logged(LATER, added("/a", "of another session")),
        );
        let (log, first) = next(open(home.path()), "/a").await;
        let (_, second) = next(log, "/a").await;
        assert_eq!(
            [first, second],
            [json!({"content": "first"}), json!({"content": "second"})]
        );
    }

    /// An edit without a match costs nobody else theirs, and no edit ever gets the text of another.
    #[tokio::test]
    async fn an_edit_of_other_files_is_not_the_same_edit() {
        let home = tempfile::tempdir().unwrap();
        let both =
            json!({"/b": {"type": "add", "content": "b"}, "/c": {"type": "add", "content": "c"}});
        let lines = [logged(LATER, both), logged(LATER, added("/b", "own"))];
        write(home.path(), "01", SESSION, &lines.concat());
        let (log, other) = next(open(home.path()), "/b").await;
        let (_, own) = next(log, "/b").await;
        assert_eq!([other, own], [json!({}), json!({"content": "own"})]);
    }

    #[tokio::test]
    async fn a_log_that_is_a_moment_late_is_waited_for() {
        let home = tempfile::tempdir().unwrap();
        let line = logged(LATER, added("/a", "late"));
        let (start, rest) = line.split_at(line.len() / 2);
        let file = write(home.path(), "01", SESSION, start);
        let finish = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            fs::write(&file, format!("{start}{rest}")).unwrap();
        };
        let ((_, found), ()) = tokio::join!(next(open(home.path()), "/a"), finish);
        assert_eq!(found, json!({"content": "late"}));
    }

    /// No log at all, as with a later Codex that keeps it elsewhere, slows a run down only once.
    #[tokio::test]
    async fn a_missing_log_is_waited_for_once_and_a_late_one_is_still_read_in_order() {
        let home = tempfile::tempdir().unwrap();
        let began = std::time::Instant::now();
        let mut log = open(home.path());
        for _ in 0..20 {
            let found;
            (log, found) = next(log, "/a").await;
            assert_eq!(found, json!({}));
        }
        assert!(began.elapsed() < PATIENCE * 2, "{:?}", began.elapsed());
        let missed = logged(LATER, added("/a", "missed")).repeat(20);
        let lines = missed + &logged(LATER, added("/a", "in time"));
        write(home.path(), "01", SESSION, &lines);
        assert_eq!(next(log, "/a").await.1, json!({"content": "in time"}));
    }

    #[test]
    fn the_home_is_the_one_codex_uses() {
        let env = |pairs: &[(&str, &str)]| {
            let pairs = pairs.iter();
            pairs
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect()
        };
        let cwd = Path::new("/work");
        let host = Some(Path::new("/host"));
        let home = |home, pairs: &[_]| codex_home(home, &env(pairs), cwd).unwrap();
        assert_eq!(home(host, &[("HOME", "/me")]), Path::new("/host"));
        assert_eq!(home(host, &[("CODEX_HOME", "/run")]), Path::new("/run"));
        assert_eq!(home(host, &[("CODEX_HOME", "")]), Path::new("/host"));
        assert_eq!(home(Some(Path::new("near")), &[]), Path::new("/work/near"));
        if std::env::var_os("CODEX_HOME").is_none() {
            assert_eq!(home(None, &[("HOME", "/me")]), Path::new("/me/.codex"));
        }
    }
}
