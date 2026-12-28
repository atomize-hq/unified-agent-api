use std::{
    env,
    io::{self, Write},
    time::Duration,
};

#[path = "fake_codex_stream_exec_scenarios_agent_api/script.rs"]
mod script;
#[path = "fake_codex_stream_exec_scenarios_agent_api/sessions.rs"]
mod sessions;
#[path = "fake_codex_stream_exec_scenarios_agent_api/support.rs"]
mod support;

use sessions::LAST_SESSION_ID;
use support::*;

fn main() -> io::Result<()> {
    // Cross-platform test binary used by `agent_api` tests.
    //
    // Emulates: `codex exec --json ...` by printing small JSONL sequences that trigger:
    // - per-line parse errors
    // - per-line normalize errors
    // - non-zero exits with stderr content
    // - env override assertions
    //
    // Scenario is selected via `FAKE_CODEX_SCENARIO`.
    let args: Vec<String> = env::args().collect();
    let mut out = io::stdout().lock();
    note_program(&args)?;

    if args.get(1).is_some_and(|arg| arg == "--version") {
        if let Ok(path) = env::var("FAKE_CODEX_CHECK_PID_FILE") {
            // Codex is asked what it supports and never answers.
            std::fs::write(path, std::process::id().to_string())?;
            std::thread::sleep(Duration::from_secs(60));
        }
        write_line(&mut out, "codex 1.2.3\n")?;
        return Ok(());
    }

    if args.len() >= 3 && args[1] == "features" && args[2] == "list" {
        let json = args.get(3).is_some_and(|arg| arg == "--json");
        if json && env::var_os("FAKE_CODEX_FEATURES_AS_TEXT").is_some() {
            // Codex 0.156.1 has no such flag.
            eprintln!("error: unexpected argument '--json' found");
            std::process::exit(2);
        }
        if json {
            write_line(&mut out, r#"{"features":["add_dir"]}"#)?;
            write_line(&mut out, "\n")?;
        } else {
            write_line(&mut out, "add_dir\n")?;
        }
        return Ok(());
    }

    // The test of the sandbox before a run.
    if args.get(1).is_some_and(|arg| arg == "sandbox") {
        if let Ok(words) = env::var("FAKE_CODEX_NO_SANDBOX") {
            eprintln!("{words}");
            std::process::exit(1);
        }
        return Ok(());
    }

    if args.get(1).is_some_and(|arg| arg == "--help") {
        write_line(&mut out, "Usage: codex --add-dir\n")?;
        return Ok(());
    }

    // Settings come before the command.
    if args.iter().any(|arg| arg == "app-server") {
        if !assert_current_dir(&mut out)? || !assert_env_overrides(&mut out)? {
            std::process::exit(1);
        }
        return sessions::serve(&mut out);
    }

    if !args.iter().any(|arg| arg == "exec") {
        emit_jsonl(
            &mut out,
            r#"{"type":"error","message":"expected argv to include \"exec\""}"#,
        )?;
        std::process::exit(2);
    }

    if !require_flag_present(&mut out, &args, "--json")? {
        std::process::exit(1);
    }
    if !require_flag_present(&mut out, &args, "--skip-git-repo-check")? {
        std::process::exit(1);
    }
    if let Ok(expected) = env::var("FAKE_CODEX_EXPECT_SESSION") {
        let resumed = args.iter().position(|arg| arg == "resume");
        let actual = resumed.map_or("new", |at| args[at + 1].as_str());
        assert_eq!(actual, expected, "another kind of run was requested");
    }
    if !assert_current_dir(&mut out)? {
        std::process::exit(1);
    }
    if !assert_add_dirs(&mut out, &args)? {
        std::process::exit(1);
    }
    if !assert_model(&mut out, &args)? {
        std::process::exit(1);
    }

    // Pinned exec build_exec_config: the headless Never harness override is removed
    // for AutoReview, then config/CLI overrides determine the policy. Root -a is ignored.
    if let Ok(expected) = env::var("FAKE_CODEX_EXPECT_EFFECTIVE_APPROVAL") {
        let mut configured =
            env::var("FAKE_CODEX_AUTOREVIEW_APPROVAL").unwrap_or_else(|_| "never".into());
        for pair in args.windows(2) {
            if pair[0] == "--config" || pair[0] == "-c" {
                if let Some(value) = pair[1].strip_prefix("approval_policy=") {
                    configured = value.trim_matches('"').to_string();
                }
            }
        }
        let effective = if has_flag(&args, "--dangerously-bypass-approvals-and-sandbox") {
            "never"
        } else {
            configured.as_str()
        };
        assert_eq!(
            effective, expected,
            "effective approval policy must preserve intent"
        );
    }

    // Optional argv validation used by exec-policy tests.
    if let Ok(expected_sandbox) = env::var("FAKE_CODEX_EXPECT_SANDBOX") {
        let sandbox = flag_value(&args, "--sandbox");
        if !require_eq(
            &mut out,
            "--sandbox",
            sandbox,
            Some(expected_sandbox.as_str()),
        )? {
            std::process::exit(1);
        }
    }
    if let Ok(expected_approval) = env::var("FAKE_CODEX_EXPECT_APPROVAL") {
        if expected_approval == "<absent>" {
            if has_flag(&args, "--ask-for-approval") {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"did not expect --ask-for-approval"}"#,
                )?;
                std::process::exit(1);
            }
        } else {
            let approval = flag_value(&args, "--ask-for-approval");
            if !require_eq(
                &mut out,
                "--ask-for-approval",
                approval,
                Some(expected_approval.as_str()),
            )? {
                std::process::exit(1);
            }
        }
    }

    // Optional argv validation used by external-sandbox exec-policy conformance tests.
    if let Ok(expect_bypass) = env::var("FAKE_CODEX_EXPECT_DANGEROUS_BYPASS") {
        if !expect_bypass.trim().is_empty() {
            const BYPASS_FLAG: &str = "--dangerously-bypass-approvals-and-sandbox";
            let bypass_count = args.iter().filter(|arg| *arg == BYPASS_FLAG).count();
            if bypass_count != 1 {
                emit_jsonl(
                    &mut out,
                    &format!(
                        r#"{{"type":"error","message":"expected {BYPASS_FLAG} exactly once, got {bypass_count}"}}"#
                    ),
                )?;
                std::process::exit(1);
            }

            for forbidden in ["--full-auto", "--ask-for-approval", "--sandbox"] {
                if has_flag(&args, forbidden) {
                    emit_jsonl(
                        &mut out,
                        &format!(
                            r#"{{"type":"error","message":"did not expect forbidden flag: {forbidden}"}}"#
                        ),
                    )?;
                    std::process::exit(1);
                }
            }
        }
    }

    let scenario = env::var("FAKE_CODEX_SCENARIO").unwrap_or_else(|_| "ok".to_string());
    match scenario.as_str() {
        "flood" => flood(&mut out)?,
        #[cfg(unix)]
        "closes_its_output_first" => closes_its_output_first(&mut out)?,
        "resume_last_run_hangs" => {
            // Codex holds the prompt back and then never ends.
            if let Ok(path) = env::var("FAKE_CODEX_RUN_PID_FILE") {
                std::fs::write(path, std::process::id().to_string())?;
            }
            std::thread::sleep(Duration::from_secs(60));
        }
        "fork" | "fork_hangs" | "fork_names_the_source" | "fork_not_found" | "fork_script" => {
            let source = args.iter().skip_while(|arg| *arg != "fork").nth(1);
            let source = source.expect("a fork");
            assert_eq!(args.last().map(String::as_str), Some("-"));
            if !assert_stdin_prompt(&mut out, "hello", Duration::from_secs(1))? {
                std::process::exit(1);
            }
            if scenario == "fork_not_found" {
                let raw = no_rollout_found(source).replace("resume", "fork");
                eprintln!("{raw} RAW-FORK-SECRET");
                std::process::exit(1);
            }
            let id = match scenario.as_str() {
                "fork_names_the_source" => source,
                _ => "child-session",
            };
            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.started","thread_id":"{id}"}}"#),
            )?;
            if scenario == "fork_script" {
                return script::play(&mut out);
            }
            if scenario != "fork" {
                std::thread::sleep(Duration::from_secs(60));
            }
            emit_jsonl(&mut out, r#"{"type":"turn.started"}"#)?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":3,"reasoning_output_tokens":1}}"#,
            )?;
        }
        "resume_last_other_session" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.resumed","thread_id":"someone-elses"}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.started","thread_id":"someone-elses","turn_id":"turn-1"}"#,
            )?;
            std::thread::sleep(Duration::from_secs(60));
        }
        "resume_last_assert" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", LAST_SESSION_ID, "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume 0199bbbb-0000-7000-8000-000000001a57 -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.resumed","thread_id":"{LAST_SESSION_ID}"}}"#),
            )?;
        }
        "add_dirs_runtime_rejection_resume_last" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", LAST_SESSION_ID, "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume 0199bbbb-0000-7000-8000-000000001a57 -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.resumed","thread_id":"{LAST_SESSION_ID}"}}"#),
            )?;
            emit_add_dirs_runtime_rejection(&mut out)?;
            std::process::exit(1);
        }
        "add_dirs_runtime_rejection_resume_last_buffered_tail" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", LAST_SESSION_ID, "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume 0199bbbb-0000-7000-8000-000000001a57 -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.resumed","thread_id":"{LAST_SESSION_ID}"}}"#),
            )?;
            emit_buffered_turn_events(&mut out, LAST_SESSION_ID)?;
            emit_add_dirs_runtime_rejection(&mut out)?;
            std::process::exit(1);
        }
        "resume_id_assert" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;
            let expected_id = require_env_var(&mut out, "FAKE_CODEX_EXPECT_RESUME_ID")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", expected_id.as_str(), "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume <ID> -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.resumed","thread_id":"{expected_id}"}}"#),
            )?;
        }
        "add_dirs_runtime_rejection_resume_id" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;
            let expected_id = require_env_var(&mut out, "FAKE_CODEX_EXPECT_RESUME_ID")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", expected_id.as_str(), "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume <ID> -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.resumed","thread_id":"{expected_id}"}}"#),
            )?;
            emit_add_dirs_runtime_rejection(&mut out)?;
            std::process::exit(1);
        }
        "add_dirs_runtime_rejection_resume_id_buffered_tail" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;
            let expected_id = require_env_var(&mut out, "FAKE_CODEX_EXPECT_RESUME_ID")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", expected_id.as_str(), "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume <ID> -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.resumed","thread_id":"{expected_id}"}}"#),
            )?;
            emit_buffered_turn_events(&mut out, &expected_id)?;
            emit_add_dirs_runtime_rejection(&mut out)?;
            std::process::exit(1);
        }
        // Codex 0.156.1 starts a new session when `--last` matches none, and reports success.
        "resume_last_no_session"
        | "resume_last_lookup_refuses"
        | "resume_last_lookup_fails"
        | "resume_last_lookup_hangs" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"a-new-session"}"#,
            )?;
        }
        "resume_last_not_found" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", LAST_SESSION_ID, "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume 0199bbbb-0000-7000-8000-000000001a57 -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            eprintln!("{}", no_rollout_found(LAST_SESSION_ID));
            std::process::exit(1);
        }
        "resume_last_not_found_buffered_transport_errors" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", LAST_SESSION_ID, "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume 0199bbbb-0000-7000-8000-000000001a57 -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_buffered_transport_errors(&mut out, "no session found")?;
            std::process::exit(1);
        }
        "resume_id_not_found" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;
            let expected_id = require_env_var(&mut out, "FAKE_CODEX_EXPECT_RESUME_ID")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", expected_id.as_str(), "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume <ID> -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            eprintln!("{}", no_rollout_found(&expected_id));
            std::process::exit(1);
        }
        "resume_id_not_found_buffered_transport_errors" => {
            let expected_prompt = require_env_var(&mut out, "FAKE_CODEX_EXPECT_PROMPT")?;
            let expected_id = require_env_var(&mut out, "FAKE_CODEX_EXPECT_RESUME_ID")?;

            let ok = contains_ordered_subsequence(
                &args,
                &["exec", "--json", "resume", expected_id.as_str(), "-"],
            );
            if !ok {
                emit_jsonl(
                    &mut out,
                    r#"{"type":"error","message":"missing argv subsequence: exec --json resume <ID> -"}"#,
                )?;
                std::process::exit(1);
            }

            if !assert_stdin_prompt(&mut out, &expected_prompt, Duration::from_secs(1))? {
                std::process::exit(1);
            }

            emit_buffered_transport_errors(&mut out, "session not found")?;
            std::process::exit(1);
        }
        // Stable scenario name used by SEAM-4 explicit cancellation integration tests.
        "block_until_killed" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            {
                let mut err = io::stderr().lock();
                writeln!(err, "RAW-STDERR-SECRET-CANCEL")?;
                err.flush()?;
            }

            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        // Stable scenario name used by SEAM-4 drop receiver regression integration tests.
        "many_events_then_exit" => {
            const MANY_EVENTS_N: usize = 200;
            let padding = "x".repeat(1024);

            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            for idx in 0..MANY_EVENTS_N {
                emit_jsonl(
                    &mut out,
                    &format!(
                        r#"{{"type":"turn.started","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-{idx}","padding":"{padding}"}}"#
                    ),
                )?;
            }
        }
        "env_assert" => {
            if !assert_env_overrides(&mut out)? {
                std::process::exit(1);
            }
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
        }
        "tool_lifecycle_ok" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.started","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"item.started","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1","item_id":"item-tool-1","item_type":"command_execution","content":{"command":"echo hi"}}"#,
            )?;
            // Sentinels appear only in tool output fields (stdout/stderr) so leak assertions are meaningful.
            emit_jsonl(
                &mut out,
                r#"{"type":"item.delta","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1","item_id":"item-tool-1","item_type":"command_execution","delta":{"stdout":"STDOUT-SENTINEL-DO-NOT-LEAK","stderr":"STDERR-SENTINEL-DO-NOT-LEAK"}}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"item.completed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1","item_id":"item-tool-1","item_type":"command_execution","content":{"command":"echo hi","stdout":"ok","stderr":"warn","exit_code":0}}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.completed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
        }
        "tool_lifecycle_fail_unknown_type" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.started","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
            // No top-level item_type, so attribution is not deterministic and should map to Error.
            emit_jsonl(
                &mut out,
                r#"{"type":"item.failed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1","item_id":"item-tool-1","error":{"message":"benign failure"}}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.completed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
        }
        "tool_lifecycle_fail_known_type" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.started","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
            // IMPORTANT: item_type must be top-level (not nested under an "extra" object) so it
            // lands in ItemFailure.extra["item_type"].
            emit_jsonl(
                &mut out,
                r#"{"type":"item.failed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1","item_id":"item-tool-1","item_type":"command_execution","error":{"message":"benign failure"}}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.completed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
        }
        "parse_error_midstream" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            write_line(&mut out, "THIS IS NOT JSON RAW-LINE-SECRET-PARSE\n")?;
            emit_jsonl(
                &mut out,
                r#"{"type":"turn.started","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"turn-1"}"#,
            )?;
        }
        "normalize_error_midstream" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","secret":"RAW-LINE-SECRET-NORM"}"#,
            )?;
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
        }
        "nonzero_exit" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            eprintln!("RAW-STDERR-SECRET");
            std::process::exit(3);
        }
        "add_dirs_runtime_rejection_exec" => {
            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_add_dirs_runtime_rejection(&mut out)?;
            std::process::exit(runtime_rejection_exit_code()?);
        }
        "model_runtime_rejection_after_thread_started" => {
            let secret = require_env_var(&mut out, "FAKE_CODEX_MODEL_RUNTIME_REJECTION_SECRET")?;
            let model = flag_value(&args, "--model").unwrap_or("<missing>");

            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_jsonl(
                &mut out,
                &format!(
                    r#"{{"type":"error","message":"unknown model: {model} ({secret})","code":"model_runtime_rejection"}}"#
                ),
            )?;
            std::process::exit(runtime_rejection_exit_code()?);
        }
        "model_runtime_rejection_after_buffered_events" => {
            let secret = require_env_var(&mut out, "FAKE_CODEX_MODEL_RUNTIME_REJECTION_SECRET")?;
            let model = flag_value(&args, "--model").unwrap_or("<missing>");

            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_buffered_turn_events(&mut out, "0199bbbb-0000-7000-8000-000000000001")?;
            emit_jsonl(
                &mut out,
                &format!(
                    r#"{{"type":"error","message":"unknown model: {model} ({secret})","code":"model_runtime_rejection"}}"#
                ),
            )?;
            std::process::exit(runtime_rejection_exit_code()?);
        }
        "model_substring_transport_error_after_thread_started" => {
            let model = flag_value(&args, "--model").unwrap_or("<missing>");

            emit_jsonl(
                &mut out,
                r#"{"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"}"#,
            )?;
            emit_jsonl(
                &mut out,
                &format!(
                    r#"{{"type":"error","message":"transport failure while routing request for model {model}"}}"#
                ),
            )?;
            std::process::exit(runtime_rejection_exit_code()?);
        }
        _ => {
            let resumed = args.iter().skip_while(|arg| *arg != "resume").nth(1);
            let id = resumed.map_or("0199bbbb-0000-7000-8000-000000000001", String::as_str);
            emit_jsonl(
                &mut out,
                &format!(r#"{{"type":"thread.started","thread_id":"{id}"}}"#),
            )?;
        }
    }

    Ok(())
}

/// What Codex 0.156.1 prints before it exits for an id that names no session.
fn no_rollout_found(id: &str) -> String {
    format!(
        "Error: thread/resume: thread/resume failed: no rollout found for thread id {id} (code -32600)"
    )
}
