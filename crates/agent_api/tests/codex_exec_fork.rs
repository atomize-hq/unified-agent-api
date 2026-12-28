#![cfg(all(unix, feature = "codex"))]
//! A fork is one `codex exec ... fork <id> -`: its command line, its session, its limit and its processes.
use std::{collections::BTreeMap, path::Path, time::Duration};

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperCompletion, AgentWrapperEvent, AgentWrapperRunRequest,
    AgentWrapperUsageScope,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

#[path = "codex_exec_fork/quiet.rs"]
mod quiet;

const SOURCE: &str = "0199aaaa-1111-7111-8111-111111111111";

struct Ended {
    events: Vec<AgentWrapperEvent>,
    /// When each event came.
    arrived: Vec<Duration>,
    completion: Result<AgentWrapperCompletion, String>,
    /// The exit code of each process of the run, and whether any was stopped by a signal.
    processes: Vec<Option<i32>>,
    /// The arguments of each program that was started.
    programs: Vec<Vec<String>>,
}

impl Ended {
    fn failure(&self) -> &str {
        self.completion.as_ref().expect_err("a failed run")
    }

    fn named(&self) -> Vec<&str> {
        let data = self.events.iter().filter_map(|event| event.data.as_ref());
        data.filter_map(|data| data["session"]["id"].as_str())
            .collect()
    }
}

#[derive(Default)]
struct Fork<'a> {
    scenario: &'a str,
    /// `None` for the last session.
    id: Option<&'a str>,
    options: Vec<(&'a str, Value)>,
    timeout: Option<Duration>,
    model_of_the_host: Option<&'a str>,
    /// Cancels the run at the first event like this.
    cancel_at: Option<fn(&AgentWrapperEvent) -> bool>,
    /// What the program prints after it named the new session.
    script: Vec<Value>,
}

async fn run(folder: &Path, fork: Fork<'_>) -> Ended {
    let log = folder.join("programs");
    let _ = std::fs::remove_file(&log);
    let script = folder.join("script");
    let lines = fork.script.iter().map(|step| format!("{step}\n"));
    std::fs::write(&script, lines.collect::<String>()).unwrap();
    let env = [
        ("FAKE_CODEX_SCENARIO", fork.scenario.to_string()),
        ("FAKE_CODEX_PROGRAM_LOG", log.display().to_string()),
        ("FAKE_CODEX_SCRIPT", script.display().to_string()),
        ("CODEX_HOME", folder.join("home").display().to_string()),
    ];
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_stream_exec_scenarios_agent_api").into()),
        env: env.map(|(name, value)| (name.to_string(), value)).into(),
        model: fork.model_of_the_host.map(str::to_string),
        allow_external_sandbox_exec: true,
        ..Default::default()
    });
    let selector = match fork.id {
        Some(id) => json!({"selector": "id", "id": id}),
        None => json!({"selector": "last"}),
    };
    let mut extensions: BTreeMap<_, _> =
        [("agent_api.session.fork.v1".to_string(), selector)].into();
    let options = fork.options.into_iter();
    extensions.extend(options.map(|(key, value)| (key.to_string(), value)));
    let run = backend
        .run_control(AgentWrapperRunRequest {
            prompt: "hello".into(),
            working_dir: Some(folder.into()),
            timeout: fork.timeout,
            extensions,
            ..Default::default()
        })
        .await
        .unwrap();
    let settled = run.cancel.process_settlement().unwrap();
    let mut stream = run.handle.events;
    let reading = async {
        let started = std::time::Instant::now();
        let (mut events, mut arrived) = (Vec::new(), Vec::new());
        while let Some(event) = stream.next().await {
            if fork.cancel_at.is_some_and(|is_time| is_time(&event)) {
                run.cancel.cancel();
            }
            arrived.push(started.elapsed());
            events.push(event);
        }
        (events, arrived)
    };
    let limit = Duration::from_secs(20);
    let ended = async { tokio::join!(reading, run.handle.completion, settled) };
    let ((events, arrived), completion, settled) =
        tokio::time::timeout(limit, ended).await.unwrap();
    assert!(settled.acknowledged);
    let programs = std::fs::read_to_string(&log).unwrap_or_default();
    let programs = programs.lines().map(|line| {
        let line: Value = serde_json::from_str(line).unwrap();
        serde_json::from_value(line["args"].clone()).unwrap()
    });
    Ended {
        events,
        arrived,
        completion: completion.map_err(|error| error.to_string()),
        processes: settled
            .observations
            .unwrap()
            .iter()
            .map(|process| process.status.unwrap().code())
            .collect(),
        programs: programs.collect(),
    }
}

/// The arguments without the settings that every run gets, and without the wrapper's own output file.
fn told(program: &[String]) -> Vec<&str> {
    let mut told = Vec::new();
    let mut words = program.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--config" | "--output-last-message" => {
                words.next().unwrap();
            }
            word => told.push(word),
        }
    }
    told
}

const PLAIN: [&str; 5] = [
    "exec",
    "--color",
    "never",
    "--skip-git-repo-check",
    "--json",
];

#[tokio::test]
async fn a_fork_is_one_exec_with_every_option_before_the_word_fork() {
    let folder = tempfile::tempdir().unwrap();
    let extra = folder.path().join("extra");
    std::fs::create_dir(&extra).unwrap();
    let extra = extra.display().to_string();
    let never = ["--ask-for-approval", "never"];
    let level = |level: &str| ("agent_api.exec.safety_level.v1", json!(level));
    let external = ("agent_api.exec.external_sandbox.v1", json!(true));
    let bypass = ["--dangerously-bypass-approvals-and-sandbox"].to_vec();
    let sandboxed = |mode: &'static str| [never.as_slice(), &["--sandbox", mode]].concat();
    for (options, before, after) in [
        (vec![], sandboxed("workspace-write"), vec![]),
        // Its sandbox is in the settings, see `codex_enforced_sandbox.rs`.
        (vec![level("read_only")], never.to_vec(), vec![]),
        (
            vec![level("full_access")],
            sandboxed("danger-full-access"),
            vec![],
        ),
        (vec![external], bypass, vec![]),
        (
            vec![
                ("agent_api.config.model.v1", json!("asked-for")),
                ("agent_api.exec.add_dirs.v1", json!({"dirs": ["extra"]})),
            ],
            sandboxed("workspace-write"),
            vec!["--model", "asked-for", "--add-dir", &extra],
        ),
    ] {
        let fork = Fork {
            scenario: "fork",
            id: Some(SOURCE),
            options,
            ..Fork::default()
        };
        let ended = run(folder.path(), fork).await;
        assert!(ended.completion.is_ok(), "{:?}", ended.completion);
        // Turning Codex's own sandbox off is said before anything else, and only then.
        let first = ended.events[0].message.as_deref().unwrap_or_default();
        let is_external = before.len() == 1;
        assert_eq!(
            first.starts_with("DANGEROUS: external sandbox"),
            is_external
        );
        let program = ended.programs.last().unwrap();
        let expected = [before, PLAIN.to_vec(), after, vec!["fork", SOURCE, "-"]].concat();
        assert_eq!(told(program), expected);
    }
}

/// The model that the host set for every run counts for a fork too. The request's own still wins.
#[tokio::test]
async fn a_fork_uses_the_hosts_model_unless_the_request_names_one() {
    let folder = tempfile::tempdir().unwrap();
    for asked in [None, Some("asked-for")] {
        let options = asked.map(|model| ("agent_api.config.model.v1", json!(model)));
        let fork = Fork {
            scenario: "fork",
            id: Some(SOURCE),
            options: options.into_iter().collect(),
            model_of_the_host: Some("of-the-host"),
            ..Fork::default()
        };
        let ended = run(folder.path(), fork).await;
        let model = asked.unwrap_or("of-the-host");
        let program = told(ended.programs.last().unwrap()).join(" ");
        assert!(program.contains(&format!("--model {model} ")), "{program}");
    }
}

#[tokio::test]
async fn the_caller_gets_the_new_session_and_counts_that_include_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    for (id, processes) in [(Some(SOURCE), 2), (None, 3)] {
        let fork = Fork {
            scenario: "fork",
            id,
            ..Fork::default()
        };
        let ended = run(folder.path(), fork).await;
        let completion = ended.completion.as_ref().unwrap();
        assert_eq!(ended.named(), ["child-session"]);
        // This run says nothing at all, and is a success all the same.
        assert!(completion.status.success() && completion.final_text.is_none());
        assert!(ended.events.iter().all(|event| event.text.is_none()));
        let data = completion.data.as_ref().unwrap();
        assert_eq!(data["session"]["id"], "child-session");
        let usage = completion.usage.unwrap();
        assert_eq!(usage.input_tokens, 10);
        assert_eq!(usage.covers, AgentWrapperUsageScope::Session);
        assert_eq!(ended.processes, vec![Some(0); processes]);
        let source = id.unwrap_or("0199bbbb-0000-7000-8000-000000001a57");
        assert!(ended.programs.last().unwrap().ends_with(&[
            "fork".into(),
            source.into(),
            "-".into()
        ]));
    }
}

/// Never a fresh session instead, and nothing of what Codex printed.
#[tokio::test]
async fn a_fork_of_nothing_fails_and_starts_no_session() {
    let folder = tempfile::tempdir().unwrap();
    // The first of them is the test of the sandbox.
    for (scenario, id, message, programs) in [
        ("resume_last_no_session", None, "no session found", 2),
        (
            "resume_last_lookup_fails",
            None,
            "codex app-server rpc error",
            2,
        ),
        (
            "resume_last_lookup_names_an_option",
            None,
            "codex app-server rpc error",
            2,
        ),
        (
            "resume_last_lookup_repeats_a_page",
            None,
            "codex app-server rpc error",
            2,
        ),
        ("fork_not_found", Some(SOURCE), "session not found", 2),
        ("fork", Some("--last"), "session not found", 0),
    ] {
        let fork = Fork {
            scenario,
            id,
            ..Fork::default()
        };
        let ended = run(folder.path(), fork).await;
        assert!(
            ended.failure().ends_with(message),
            "{scenario}: {}",
            ended.failure()
        );
        assert_eq!(ended.programs.len(), programs, "{scenario}");
        assert_eq!(ended.processes.len(), programs, "{scenario}");
        let errors = ended
            .events
            .iter()
            .filter_map(|event| event.message.as_deref());
        assert_eq!(errors.collect::<Vec<_>>(), [message], "{scenario}");
        assert!(!format!("{:?}", ended.events).contains("SECRET"));
        assert!(ended.named().is_empty(), "{scenario}");
    }
}

/// Codex takes an id in any case, without hyphens or in braces, and reports it in one spelling.
#[tokio::test]
async fn work_in_the_forked_session_itself_is_stopped() {
    let folder = tempfile::tempdir().unwrap();
    for id in [Some(SOURCE), None] {
        let fork = Fork {
            scenario: "fork_names_the_source",
            id,
            ..Fork::default()
        };
        let ended = run(folder.path(), fork).await;
        let message = "codex continued the session instead of forking it";
        assert!(ended.failure().ends_with(message), "{}", ended.failure());
        assert!(ended.named().is_empty());
        assert_eq!(ended.processes.last(), Some(&None), "it was stopped");
    }
}

#[tokio::test]
async fn cancelling_a_fork_stops_its_process_and_keeps_its_name() {
    let folder = tempfile::tempdir().unwrap();
    let fork = Fork {
        scenario: "fork_hangs",
        id: Some(SOURCE),
        // No limit at all, so only the caller ends it.
        timeout: Some(Duration::ZERO),
        cancel_at: Some(|event| event.data.is_some()),
        ..Fork::default()
    };
    let ended = run(folder.path(), fork).await;
    assert!(ended.failure().ends_with("cancelled"));
    assert_eq!(ended.named(), ["child-session"]);
    assert_eq!(ended.processes, [Some(0), None], "the sandbox, the run");
}

#[tokio::test]
async fn the_time_limit_covers_a_fork_and_its_lookup() {
    let folder = tempfile::tempdir().unwrap();
    for (scenario, id, processes) in [
        // The test of the sandbox is one of them, and is reported after a lookup.
        ("fork_hangs", Some(SOURCE), vec![Some(0), None]),
        ("fork_hangs", None, vec![Some(0), Some(0), None]),
        ("resume_last_lookup_hangs", None, vec![None, Some(0)]),
    ] {
        let fork = Fork {
            scenario,
            id,
            timeout: Some(Duration::from_millis(900)),
            ..Fork::default()
        };
        let ended = run(folder.path(), fork).await;
        assert!(ended.failure().contains("timeout"), "{}", ended.failure());
        assert_eq!(ended.processes, processes, "{scenario} {id:?}");
    }
}
